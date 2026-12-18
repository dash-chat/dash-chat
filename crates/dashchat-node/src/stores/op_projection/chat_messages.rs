//! The messages of each chat, as the frontend shows them.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use p2panda::Hash;

use super::{EditView, OpProjection, TombstoneReason, hash_from_db};
use crate::{
    AgentId, ChatMessageContent, ChatRef, DELETE_WINDOW_MICROS, DeleteError, DeviceId, OpReference,
    ReplyError,
};

pub(super) const TABLES: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS chat_messages (
        chat_kind INTEGER NOT NULL,
        chat_key BLOB NOT NULL,
        hash_fn INTEGER NOT NULL,
        digest BLOB NOT NULL,
        author BLOB NOT NULL,
        timestamp INTEGER NOT NULL,
        lamport INTEGER NOT NULL,
        content BLOB,
        state INTEGER NOT NULL DEFAULT 0,
        op_hash BLOB NOT NULL,
        PRIMARY KEY (chat_kind, chat_key, hash_fn, digest)
    )",
    "CREATE TABLE IF NOT EXISTS chat_message_reactions (
        chat_kind INTEGER NOT NULL,
        chat_key BLOB NOT NULL,
        hash_fn INTEGER NOT NULL,
        digest BLOB NOT NULL,
        author BLOB NOT NULL,
        timestamp INTEGER NOT NULL,
        emoji TEXT,
        PRIMARY KEY (chat_kind, chat_key, hash_fn, digest, author)
    )",
];

/// A message of a chat. Its reference is the same in every log the message
/// was published to, so a message replayed from a preaccept log into the
/// chat's space is one message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageView {
    pub reference: OpReference,
    /// The operation the message was first seen in.
    pub hash: Hash,
    pub author: DeviceId,
    pub timestamp: u64,
    pub lamport: u64,
    /// Absent once the message was deleted for everyone.
    pub content: Option<ChatMessageContent>,
    /// The emoji each agent currently reacts with. Empty once deleted.
    pub reactions: BTreeMap<AgentId, String>,
    /// The valid edits, oldest first: the last one holds the current text.
    pub edits: Vec<EditView>,
    /// The message this one replies to, when that message is still shown
    /// with its content.
    pub reply_to: Option<OpReference>,
}

const LIVE: u8 = 0;
const DELETED_FOR_EVERYONE: u8 = 1;
/// Kept, without its content, so that what names the message later can
/// still be checked against it. Never shown.
const DELETED_FOR_ME: u8 = 2;

pub(super) fn chat_key(chat: ChatRef) -> (u8, Vec<u8>) {
    match chat {
        ChatRef::Direct(peer) => (0, peer.as_bytes().to_vec()),
        ChatRef::Group(chat_id) => (1, chat_id.to_vec()),
    }
}

impl OpProjection {
    /// The messages of `chat`, by lamport, then timestamp, then author.
    pub async fn messages(&self, chat: ChatRef) -> anyhow::Result<Vec<MessageView>> {
        let (kind, key) = chat_key(chat);
        let rows: Vec<(u8, Vec<u8>, DeviceId, i64, i64, Option<Vec<u8>>, Vec<u8>)> =
            sqlx::query_as(
                "SELECT hash_fn, digest, author, timestamp, lamport, content, op_hash
             FROM chat_messages
             WHERE chat_kind = ? AND chat_key = ? AND state != ?
             ORDER BY lamport, timestamp, author",
            )
            .bind(kind)
            .bind(key)
            .bind(DELETED_FOR_ME)
            .fetch_all(&mut *self.conn().await?)
            .await?;
        let mut reactions = self.reactions(chat).await?;
        let mut messages = rows
            .into_iter()
            .map(
                |(hash_fn, digest, author, timestamp, lamport, content, op_hash)| {
                    let reactions = reactions.remove(&(hash_fn, digest.clone()));
                    Ok(MessageView {
                        hash: hash_from_db(op_hash)?,
                        reply_to: None,
                        edits: Vec::new(),
                        reactions: reactions.filter(|_| content.is_some()).unwrap_or_default(),
                        reference: OpReference {
                            hash_fn: serde_json::from_value(hash_fn.into())?,
                            digest,
                        },
                        author,
                        timestamp: timestamp as u64,
                        lamport: lamport as u64,
                        content: content
                            .map(|content| p2panda_core::cbor::decode_cbor(&content[..]))
                            .transpose()?,
                    })
                },
            )
            .collect::<anyhow::Result<Vec<_>>>()?;
        let shown: BTreeSet<_> = messages
            .iter()
            .filter(|message| message.content.is_some())
            .map(|message| message.reference.clone())
            .collect();
        for message in &mut messages {
            let Some(content) = &message.content else {
                continue;
            };
            message.edits = self.edits_of(chat, &message.reference).await?;
            if let Some(reply) = &content.reply {
                let replied_to = self.message_root(chat, reply).await?;
                message.reply_to = Some(replied_to).filter(|root| shown.contains(root));
            }
        }
        Ok(messages)
    }

    /// Idempotent: a message already held under `reference` is kept.
    /// `deleted` is why the message is tombstoned already, if it is: its
    /// content is then not kept.
    pub(super) async fn add_message(
        &self,
        chat: ChatRef,
        reference: &OpReference,
        hash: Hash,
        author: DeviceId,
        timestamp: u64,
        content: &ChatMessageContent,
        deleted: Option<TombstoneReason>,
    ) -> anyhow::Result<()> {
        let (kind, key) = chat_key(chat);
        let state = match deleted {
            None => LIVE,
            Some(TombstoneReason::DeletedForEveryone) => DELETED_FOR_EVERYONE,
            Some(TombstoneReason::DeletedForMe) => DELETED_FOR_ME,
        };
        let stored = match deleted {
            None => Some(p2panda_core::cbor::encode_cbor(content)?),
            Some(_) => None,
        };
        sqlx::query(
            "INSERT OR IGNORE INTO chat_messages
             (chat_kind, chat_key, hash_fn, digest, author, timestamp, lamport, content, op_hash,
              state)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(kind)
        .bind(key)
        .bind(reference.hash_fn as u8)
        .bind(&reference.digest)
        .bind(author)
        .bind(timestamp as i64)
        .bind(content.lamport as i64)
        .bind(stored)
        .bind(hash.as_bytes().to_vec())
        .bind(state)
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    /// Drop the content of the message `reference` names in `chat`, leaving
    /// the row to stand for a message deleted for everyone.
    pub(super) async fn clear_message(
        &self,
        chat: ChatRef,
        reference: &OpReference,
    ) -> anyhow::Result<()> {
        let (kind, key) = chat_key(chat);
        sqlx::query(
            "UPDATE chat_messages SET content = NULL, state = ?
             WHERE chat_kind = ? AND chat_key = ? AND hash_fn = ? AND digest = ? AND state = ?",
        )
        .bind(DELETED_FOR_EVERYONE)
        .bind(kind)
        .bind(key)
        .bind(reference.hash_fn as u8)
        .bind(&reference.digest)
        .bind(LIVE)
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    /// Hide the message `reference` names in `chat`, with its edits and
    /// reactions: it was deleted for us.
    pub(super) async fn hide_message(
        &self,
        chat: ChatRef,
        reference: &OpReference,
    ) -> anyhow::Result<()> {
        let (kind, key) = chat_key(chat);
        self.remove_edits_of(chat, reference).await?;
        sqlx::query(
            "UPDATE chat_messages SET content = NULL, state = ?
             WHERE chat_kind = ? AND chat_key = ? AND hash_fn = ? AND digest = ?",
        )
        .bind(DELETED_FOR_ME)
        .bind(kind)
        .bind(key.clone())
        .bind(reference.hash_fn as u8)
        .bind(&reference.digest)
        .execute(&mut *self.conn().await?)
        .await?;
        sqlx::query(
            "DELETE FROM chat_message_reactions
             WHERE chat_kind = ? AND chat_key = ? AND hash_fn = ? AND digest = ?",
        )
        .bind(kind)
        .bind(key)
        .bind(reference.hash_fn as u8)
        .bind(&reference.digest)
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    /// Check a delete for everyone against the message its targets name.
    /// The targets must be one message of `chat` and every valid edit of
    /// it, the deleter must have written the message, and the delete must
    /// fall within [`DELETE_WINDOW_MICROS`] of it. Returns whether there is
    /// anything left to delete: `false` when the message is deleted already,
    /// for everyone or for us.
    pub async fn check_delete(
        &self,
        chat: ChatRef,
        deleter: DeviceId,
        timestamp: u64,
        targets: &BTreeSet<OpReference>,
    ) -> anyhow::Result<Result<bool, DeleteError>> {
        let (kind, key) = chat_key(chat);
        let mut found = None;
        for target in targets {
            let row: Option<(DeviceId, i64, u8)> = sqlx::query_as(
                "SELECT author, timestamp, state FROM chat_messages
                 WHERE chat_kind = ? AND chat_key = ? AND hash_fn = ? AND digest = ?",
            )
            .bind(kind)
            .bind(key.clone())
            .bind(target.hash_fn as u8)
            .bind(&target.digest)
            .fetch_optional(&mut *self.conn().await?)
            .await?;
            let Some(row) = row else { continue };
            if found.replace((target, row)).is_some() {
                return Ok(Err(DeleteError::IncompleteChain));
            }
        }
        let Some((root, (author, message_timestamp, state))) = found else {
            return Ok(Err(DeleteError::TargetNotFound));
        };
        if author != deleter {
            return Ok(Err(DeleteError::NotAuthor));
        }
        if state != LIVE {
            return Ok(Ok(false));
        }
        let edits: BTreeSet<_> = self
            .edits_of(chat, root)
            .await?
            .into_iter()
            .map(|edit| edit.reference)
            .collect();
        let named: BTreeSet<_> = targets.iter().filter(|t| *t != root).cloned().collect();
        if edits != named {
            return Ok(Err(DeleteError::IncompleteChain));
        }
        if timestamp.saturating_sub(message_timestamp as u64) > DELETE_WINDOW_MICROS {
            return Ok(Err(DeleteError::WindowExpired));
        }
        Ok(Ok(true))
    }

    /// Check that a new message may reply to the message version `target`
    /// names in `chat`: it is a message that is still shown with its
    /// content, or a valid edit of one, and it is the latest version.
    pub async fn check_reply(
        &self,
        chat: ChatRef,
        target: &OpReference,
    ) -> anyhow::Result<Result<(), ReplyError>> {
        let (kind, key) = chat_key(chat);
        let root = self.message_root(chat, target).await?;
        let state: Option<(u8,)> = sqlx::query_as(
            "SELECT state FROM chat_messages
             WHERE chat_kind = ? AND chat_key = ? AND hash_fn = ? AND digest = ?",
        )
        .bind(kind)
        .bind(key)
        .bind(root.hash_fn as u8)
        .bind(&root.digest)
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        Ok(match state {
            None => Err(ReplyError::TargetNotRepliable),
            Some((state,)) if state != LIVE => Err(ReplyError::TargetDeleted),
            Some(_) if self.is_edited(chat, target).await? => Err(ReplyError::NotLatestEdit),
            Some(_) => Ok(()),
        })
    }

    /// What a delete for everyone of the message version `target` names has
    /// to cover: the message and every valid edit of it. `target` must be
    /// the latest version.
    pub async fn delete_targets(
        &self,
        chat: ChatRef,
        target: &OpReference,
    ) -> anyhow::Result<Result<BTreeSet<OpReference>, DeleteError>> {
        if self.is_edited(chat, target).await? {
            return Ok(Err(DeleteError::NotLatestEdit));
        }
        let root = self.message_root(chat, target).await?;
        let mut targets: BTreeSet<_> = self
            .edits_of(chat, &root)
            .await?
            .into_iter()
            .map(|edit| edit.reference)
            .collect();
        targets.insert(root);
        Ok(Ok(targets))
    }

    /// The current reactions to each message of `chat`, by the message's
    /// reference. A device whose agent is not known yet does not count, and
    /// of an agent's devices the one that reacted last does.
    async fn reactions(
        &self,
        chat: ChatRef,
    ) -> anyhow::Result<BTreeMap<(u8, Vec<u8>), BTreeMap<AgentId, String>>> {
        let (kind, key) = chat_key(chat);
        let rows: Vec<(u8, Vec<u8>, DeviceId, Option<String>)> = sqlx::query_as(
            "SELECT hash_fn, digest, author, emoji FROM chat_message_reactions
             WHERE chat_kind = ? AND chat_key = ?
             ORDER BY timestamp",
        )
        .bind(kind)
        .bind(key)
        .fetch_all(&mut *self.conn().await?)
        .await?;
        let mut reactions: BTreeMap<_, BTreeMap<AgentId, String>> = BTreeMap::new();
        for (hash_fn, digest, author, emoji) in rows {
            let Some(agent) = self.lookup_contact_by_device_id(author).await? else {
                continue;
            };
            let of_message = reactions.entry((hash_fn, digest)).or_default();
            match emoji {
                Some(emoji) => of_message.insert(agent, emoji),
                None => of_message.remove(&agent),
            };
        }
        Ok(reactions)
    }

    /// Record `author`'s reaction to the message `target` names, unless a
    /// later one of theirs is held. `emoji` is `None` to take a reaction back.
    pub(super) async fn set_reaction(
        &self,
        chat: ChatRef,
        target: &OpReference,
        author: DeviceId,
        timestamp: u64,
        emoji: Option<String>,
    ) -> anyhow::Result<()> {
        let (kind, key) = chat_key(chat);
        sqlx::query(
            "INSERT INTO chat_message_reactions
             (chat_kind, chat_key, hash_fn, digest, author, timestamp, emoji)
             VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT (chat_kind, chat_key, hash_fn, digest, author) DO UPDATE
             SET timestamp = excluded.timestamp, emoji = excluded.emoji
             WHERE excluded.timestamp >= timestamp",
        )
        .bind(kind)
        .bind(key)
        .bind(target.hash_fn as u8)
        .bind(&target.digest)
        .bind(author)
        .bind(timestamp as i64)
        .bind(emoji)
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }
}
