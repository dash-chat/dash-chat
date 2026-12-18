//! The messages of each chat, as the frontend shows them.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use dashchat_utils::SeqNum;
use p2panda::Hash;

use super::{EditView, OpProjection, TombstoneReason, hash_from_db};
use crate::Log;
use crate::topic::application_log_id;
use crate::{
    AgentId, ChatMessageContent, ChatRef, DELETE_WINDOW_MICROS, DeleteError, DeviceId, HashFnId,
    OpReference, ReplyError, Topic, TopicId, topic::kind,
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
        topic_id BLOB,
        seq_num INTEGER,
        PRIMARY KEY (chat_kind, chat_key, hash_fn, digest)
    )",
    "CREATE TABLE IF NOT EXISTS chat_messages_read (
        chat_kind INTEGER NOT NULL,
        chat_key BLOB NOT NULL,
        hash_fn INTEGER NOT NULL,
        digest BLOB NOT NULL,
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
    /// Absent once the message was deleted for everyone, and for an
    /// undecryptable one.
    pub content: Option<ChatMessageContent>,
    /// The message stands for an operation whose payload does not decrypt.
    /// Its reference is then the operation's hash.
    pub undecryptable: bool,
    /// The emoji each agent currently reacts with. Empty once deleted.
    pub reactions: BTreeMap<AgentId, String>,
    /// The valid edits, oldest first: the last one holds the current text.
    pub edits: Vec<EditView>,
    /// The message this one replies to, when that message is still shown
    /// with its content.
    pub reply_to: Option<OpReference>,
    /// A device of another agent acknowledged the message.
    pub delivered: bool,
    /// One of our devices marked the message as read.
    pub read: bool,
    /// Absent for a message only seen outside the chat's own topic.
    pub place: Option<MessagePlace>,
}

/// Where a message sits in the chat's own topic, which is what a mailbox's
/// sync state and an acknowledgement count in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagePlace {
    pub topic: TopicId,
    pub log: Log,
    pub seq_num: SeqNum,
}

/// Where a page of messages starts: the place of its first message in the
/// order of [`OpProjection::messages`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageCursor {
    pub lamport: u64,
    pub timestamp: u64,
    pub author: DeviceId,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessagesPage {
    pub messages: Vec<MessageView>,
    /// What to ask the page before this one with. Absent when this page
    /// reaches the first message.
    pub next: Option<MessageCursor>,
}

type MessageRow = (
    u8,
    Vec<u8>,
    DeviceId,
    i64,
    i64,
    Option<Vec<u8>>,
    Vec<u8>,
    Option<Topic<kind::Untyped>>,
    Option<i64>,
    MessageState,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[repr(i64)]
enum MessageState {
    Live = 0,
    DeletedForEveryone = 1,
    /// Kept, without its content, so that what names the message later can
    /// still be checked against it. Never shown.
    DeletedForMe = 2,
    /// Stands for an operation whose payload does not decrypt.
    Undecryptable = 3,
}

pub(super) fn chat_key(chat: ChatRef) -> (u8, Vec<u8>) {
    match chat {
        ChatRef::Direct(peer) => (0, peer.as_bytes().to_vec()),
        ChatRef::Group(chat_id) => (1, chat_id.to_vec()),
    }
}

impl OpProjection {
    /// The messages of `chat`, by lamport, then timestamp, then author.
    pub async fn messages(&self, chat: ChatRef) -> anyhow::Result<Vec<MessageView>> {
        Ok(self.messages_page(chat, None, u32::MAX).await?.messages)
    }

    /// The `limit` messages of `chat` that come last before `before`, or
    /// last of all, in the order of [`Self::messages`]. The page holds fewer
    /// when some of them are not shown.
    pub async fn messages_page(
        &self,
        chat: ChatRef,
        before: Option<MessageCursor>,
        limit: u32,
    ) -> anyhow::Result<MessagesPage> {
        let (kind, key) = chat_key(chat);
        let mut rows: Vec<MessageRow> = sqlx::query_as(
            "SELECT hash_fn, digest, author, timestamp, lamport, content, op_hash,
                    topic_id, seq_num, state
             FROM chat_messages
             WHERE chat_kind = ? AND chat_key = ? AND state != ?
               AND (? IS NULL OR (lamport, timestamp, author) < (?, ?, ?))
             ORDER BY lamport DESC, timestamp DESC, author DESC, rowid DESC
             LIMIT ?",
        )
        .bind(kind)
        .bind(key)
        .bind(MessageState::DeletedForMe)
        .bind(before.map(|before| before.lamport as i64))
        .bind(before.map(|before| before.lamport as i64))
        .bind(before.map(|before| before.timestamp as i64))
        .bind(before.map(|before| before.author))
        .bind(limit)
        .fetch_all(&mut *self.conn().await?)
        .await?;
        rows.reverse();
        let next = rows
            .first()
            .filter(|_| rows.len() as u64 == u64::from(limit))
            .map(|row| MessageCursor {
                lamport: row.4 as u64,
                timestamp: row.3 as u64,
                author: row.2,
            });
        // Only a group is ever left; what was written while we were out of
        // it is not shown.
        let membership = match chat {
            ChatRef::Group(chat_id) => Some(self.my_membership(chat_id).await?),
            ChatRef::Direct(_) => None,
        };
        let shows = |timestamp: u64| membership.as_ref().is_none_or(|m| m.shows(timestamp));
        let mut reactions = self.reactions(chat, &shows).await?;
        let read = self.read_messages(chat).await?;
        let mut acks = BTreeMap::new();
        for topic in rows.iter().filter_map(|row| row.7) {
            if !acks.contains_key(&topic) {
                acks.insert(topic, self.delivered_acks(topic.into()).await?);
            }
        }
        let mut messages = rows
            .into_iter()
            .map(
                |(hash_fn, digest, author, timestamp, lamport, content, op_hash, topic, seq, state)| {
                    let reactions = reactions.remove(&(hash_fn, digest.clone()));
                    let acked = topic.and_then(|topic| acks.get(&topic)?.get(&author));
                    Ok(MessageView {
                        delivered: matches!((acked, seq), (Some(acked), Some(seq)) if i64::from(acked.seq) >= seq),
                        read: read.contains(&(hash_fn, digest.clone())),
                        place: topic.zip(seq).map(|(topic, seq)| {
                            let topic = TopicId::from(topic);
                            MessagePlace {
                                topic,
                                log: Log::new(author, application_log_id(topic)),
                                seq_num: seq as SeqNum,
                            }
                        }),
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
                        undecryptable: state == MessageState::Undecryptable,
                        content: content
                            .map(|content| p2panda_core::cbor::decode_cbor(&content[..]))
                            .transpose()?,
                    })
                },
            )
            .collect::<anyhow::Result<Vec<MessageView>>>()?;
        messages.retain(|message| shows(message.timestamp));
        for message in &mut messages {
            let Some(content) = &message.content else {
                continue;
            };
            message.edits = self.edits_of(chat, &message.reference).await?;
            // An edit hidden this way hides the ones made on top of it.
            let visible = message
                .edits
                .iter()
                .take_while(|edit| shows(edit.timestamp))
                .count();
            message.edits.truncate(visible);
            if let Some(reply) = &content.reply {
                let replied_to = self.message_root(chat, reply).await?;
                if self.is_shown(chat, &replied_to, &shows).await? {
                    message.reply_to = Some(replied_to);
                }
            }
        }
        Ok(MessagesPage { messages, next })
    }

    /// Whether `reference` names a message of `chat` that is shown with its
    /// content.
    async fn is_shown(
        &self,
        chat: ChatRef,
        reference: &OpReference,
        shows: &impl Fn(u64) -> bool,
    ) -> anyhow::Result<bool> {
        let (kind, key) = chat_key(chat);
        let row: Option<(MessageState, i64)> = sqlx::query_as(
            "SELECT state, timestamp FROM chat_messages
             WHERE chat_kind = ? AND chat_key = ? AND hash_fn = ? AND digest = ?",
        )
        .bind(kind)
        .bind(key)
        .bind(reference.hash_fn as u8)
        .bind(&reference.digest)
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        Ok(matches!(row, Some((MessageState::Live, timestamp)) if shows(timestamp as u64)))
    }

    /// Where the message `reference` names sits in its author's log of the
    /// chat's own topic, which is what an acknowledgement counts in. The
    /// first position recorded is kept.
    pub(super) async fn place_message(
        &self,
        chat: ChatRef,
        reference: &OpReference,
        topic: TopicId,
        seq_num: SeqNum,
    ) -> anyhow::Result<()> {
        let (kind, key) = chat_key(chat);
        sqlx::query(
            "UPDATE chat_messages SET topic_id = ?, seq_num = ?
             WHERE chat_kind = ? AND chat_key = ? AND hash_fn = ? AND digest = ?
               AND seq_num IS NULL",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(seq_num as i64)
        .bind(kind)
        .bind(key)
        .bind(reference.hash_fn as u8)
        .bind(&reference.digest)
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    /// Mark the messages `references` name in `chat` as read by us. One
    /// that is not held yet is read once it gets here.
    pub(super) async fn mark_read(
        &self,
        chat: ChatRef,
        references: &[OpReference],
    ) -> anyhow::Result<()> {
        let (kind, key) = chat_key(chat);
        for reference in references {
            sqlx::query(
                "INSERT OR IGNORE INTO chat_messages_read (chat_kind, chat_key, hash_fn, digest)
                 VALUES (?, ?, ?, ?)",
            )
            .bind(kind)
            .bind(key.clone())
            .bind(reference.hash_fn as u8)
            .bind(&reference.digest)
            .execute(&mut *self.conn().await?)
            .await?;
        }
        Ok(())
    }

    async fn read_messages(&self, chat: ChatRef) -> anyhow::Result<BTreeSet<(u8, Vec<u8>)>> {
        let (kind, key) = chat_key(chat);
        let rows: Vec<(u8, Vec<u8>)> = sqlx::query_as(
            "SELECT hash_fn, digest FROM chat_messages_read
             WHERE chat_kind = ? AND chat_key = ?",
        )
        .bind(kind)
        .bind(key)
        .fetch_all(&mut *self.conn().await?)
        .await?;
        Ok(rows.into_iter().collect())
    }

    /// How many messages of `chat` written by other devices than
    /// `my_device` are not marked as read.
    pub async fn unread_count(&self, chat: ChatRef, my_device: DeviceId) -> anyhow::Result<usize> {
        let messages = self.messages(chat).await?;
        Ok(messages
            .iter()
            .filter(|message| message.author != my_device && !message.read)
            .count())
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
            None => MessageState::Live,
            Some(TombstoneReason::DeletedForEveryone) => MessageState::DeletedForEveryone,
            Some(TombstoneReason::DeletedForMe) => MessageState::DeletedForMe,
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

    /// Add a message to `chat` that stands for the operation `hash`, whose
    /// payload does not decrypt. It sorts at `lamport`.
    pub async fn add_undecryptable(
        &self,
        chat: ChatRef,
        hash: Hash,
        author: DeviceId,
        timestamp: u64,
        lamport: u64,
    ) -> anyhow::Result<()> {
        let (kind, key) = chat_key(chat);
        sqlx::query(
            "INSERT OR IGNORE INTO chat_messages
             (chat_kind, chat_key, hash_fn, digest, author, timestamp, lamport, op_hash, state)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(kind)
        .bind(key)
        .bind(HashFnId::OpHash as u8)
        .bind(hash.as_bytes().to_vec())
        .bind(author)
        .bind(timestamp as i64)
        .bind(lamport as i64)
        .bind(hash.as_bytes().to_vec())
        .bind(MessageState::Undecryptable)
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
        .bind(MessageState::DeletedForEveryone)
        .bind(kind)
        .bind(key)
        .bind(reference.hash_fn as u8)
        .bind(&reference.digest)
        .bind(MessageState::Live)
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
        .bind(MessageState::DeletedForMe)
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
            let row: Option<(DeviceId, i64, MessageState)> = sqlx::query_as(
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
        if state != MessageState::Live {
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
        let state: Option<(MessageState,)> = sqlx::query_as(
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
            Some((state,)) if state != MessageState::Live => Err(ReplyError::TargetDeleted),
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
        shows: &impl Fn(u64) -> bool,
    ) -> anyhow::Result<BTreeMap<(u8, Vec<u8>), BTreeMap<AgentId, String>>> {
        let (kind, key) = chat_key(chat);
        let rows: Vec<(u8, Vec<u8>, DeviceId, Option<String>, i64)> = sqlx::query_as(
            "SELECT hash_fn, digest, author, emoji, timestamp FROM chat_message_reactions
             WHERE chat_kind = ? AND chat_key = ?
             ORDER BY timestamp",
        )
        .bind(kind)
        .bind(key)
        .fetch_all(&mut *self.conn().await?)
        .await?;
        let mut reactions: BTreeMap<_, BTreeMap<AgentId, String>> = BTreeMap::new();
        for (hash_fn, digest, author, emoji, timestamp) in rows {
            if !shows(timestamp as u64) {
                continue;
            }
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

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::super::chat_message_edits::EditOp;
    use super::super::tests::{device, projection};
    use super::*;
    use crate::{ChatId, EDIT_WINDOW_MICROS, EditError, HashFnId};

    fn reference(n: u8) -> OpReference {
        OpReference {
            hash_fn: HashFnId::ContentV1,
            digest: vec![n; 32],
        }
    }

    fn direct() -> ChatRef {
        ChatRef::Direct(device(9))
    }

    async fn message(db: &OpProjection, chat: ChatRef, n: u8, author: u8, timestamp: u64) {
        let content = ChatMessageContent::text_only(format!("message {n}"));
        db.add_message(
            chat,
            &reference(n),
            Hash::digest([n]),
            device(author),
            timestamp,
            &content,
            None,
        )
        .await
        .unwrap();
    }

    async fn reply(db: &OpProjection, chat: ChatRef, n: u8, to: u8) {
        let mut content = ChatMessageContent::text_only(format!("message {n}"));
        content.reply = Some(reference(to));
        db.add_message(
            chat,
            &reference(n),
            Hash::digest([n]),
            device(1),
            500,
            &content,
            None,
        )
        .await
        .unwrap();
    }

    async fn edit(
        db: &OpProjection,
        chat: ChatRef,
        n: u8,
        target: u8,
        editor: u8,
        timestamp: u64,
    ) -> bool {
        let edit = EditOp {
            reference: &reference(n),
            target: &reference(target),
            hash: Hash::digest([n]),
            editor: device(editor),
            timestamp,
            text: format!("edit {n}"),
        };
        db.add_edit(chat, edit).await.unwrap()
    }

    async fn texts(db: &OpProjection, chat: ChatRef) -> Vec<String> {
        db.messages(chat)
            .await
            .unwrap()
            .into_iter()
            .map(|m| match (m.edits.last(), m.content) {
                (Some(edit), _) => edit.text.clone(),
                (None, Some(content)) => content.message.into_inner(),
                (None, None) => "deleted".to_string(),
            })
            .collect()
    }

    #[tokio::test]
    async fn a_group_hides_what_was_written_while_we_were_out() {
        let db = projection().await;
        let chat_id = ChatId::random();
        let group = ChatRef::Group(chat_id);
        for (n, timestamp) in [(1, 10), (2, 20), (3, 30)] {
            message(&db, group, n, 1, timestamp).await;
            message(&db, direct(), n, 1, timestamp).await;
        }
        assert_eq!(texts(&db, group).await.len(), 3);

        for (n, timestamp, member) in [(1, 5, true), (2, 15, false), (3, 25, true)] {
            db.record_my_membership(chat_id, Hash::digest([n]), timestamp, member)
                .await
                .unwrap();
        }
        assert_eq!(texts(&db, group).await, ["message 1", "message 3"]);
        assert_eq!(texts(&db, direct()).await.len(), 3);

        // An edit and a reaction made while we were out are hidden too.
        assert!(edit(&db, group, 4, 1, 1, 16).await);
        db.set_reaction(group, &reference(1), device(2), 17, Some("👍".into()))
            .await
            .unwrap();
        let first = db.messages(group).await.unwrap().remove(0);
        assert!(first.edits.is_empty());
        assert!(first.reactions.is_empty());
    }

    #[tokio::test]
    async fn an_edit_must_follow_the_rules() {
        let db = projection().await;
        let chat = direct();
        message(&db, chat, 1, 1, 100).await;
        let check = |target: u8, editor: u8, timestamp: u64| {
            let db = &db;
            async move {
                db.check_edit(chat, &reference(target), device(editor), timestamp)
                    .await
                    .unwrap()
                    .err()
            }
        };

        assert_eq!(check(7, 1, 200).await, Some(EditError::TargetNotEditable));
        assert_eq!(check(1, 2, 200).await, Some(EditError::NotAuthor));
        assert_eq!(
            check(1, 1, 101 + EDIT_WINDOW_MICROS).await,
            Some(EditError::WindowExpired)
        );
        assert!(!edit(&db, chat, 2, 1, 2, 200).await);
        assert!(edit(&db, chat, 2, 1, 1, 200).await);
        // The same edit again is held already.
        assert!(edit(&db, chat, 2, 1, 1, 200).await);

        assert_eq!(check(1, 1, 300).await, Some(EditError::AlreadyEdited));
        assert!(!edit(&db, chat, 3, 1, 1, 300).await);
        assert!(edit(&db, chat, 3, 2, 1, 300).await);
        // The window is measured from the message, not from the last edit.
        assert_eq!(
            check(3, 1, 101 + EDIT_WINDOW_MICROS).await,
            Some(EditError::WindowExpired)
        );
        assert_eq!(texts(&db, chat).await, ["edit 3"]);

        db.clear_message(chat, &reference(1)).await.unwrap();
        assert_eq!(check(3, 1, 400).await, Some(EditError::TargetNotFound));
    }

    #[tokio::test]
    async fn a_delete_must_cover_one_whole_message() {
        let db = projection().await;
        let chat = direct();
        message(&db, chat, 1, 1, 100).await;
        message(&db, chat, 5, 1, 100).await;
        assert!(edit(&db, chat, 2, 1, 1, 200).await);
        let check = |deleter: u8, timestamp: u64, targets: &[u8]| {
            let db = &db;
            let targets: BTreeSet<_> = targets.iter().map(|n| reference(*n)).collect();
            async move {
                db.check_delete(chat, device(deleter), timestamp, &targets)
                    .await
                    .unwrap()
            }
        };

        assert_eq!(check(1, 300, &[7]).await, Err(DeleteError::TargetNotFound));
        assert_eq!(check(1, 300, &[1]).await, Err(DeleteError::IncompleteChain));
        assert_eq!(
            check(1, 300, &[1, 5]).await,
            Err(DeleteError::IncompleteChain)
        );
        assert_eq!(
            check(1, 300, &[1, 2, 7]).await,
            Err(DeleteError::IncompleteChain)
        );
        assert_eq!(check(2, 300, &[1, 2]).await, Err(DeleteError::NotAuthor));
        assert_eq!(
            check(1, 101 + DELETE_WINDOW_MICROS, &[1, 2]).await,
            Err(DeleteError::WindowExpired)
        );
        assert_eq!(check(1, 300, &[1, 2]).await, Ok(true));

        assert_eq!(
            db.delete_targets(chat, &reference(1)).await.unwrap(),
            Err(DeleteError::NotLatestEdit)
        );
        assert_eq!(
            db.delete_targets(chat, &reference(2)).await.unwrap(),
            Ok([reference(1), reference(2)].into())
        );

        db.clear_message(chat, &reference(1)).await.unwrap();
        db.remove_edit(chat, &reference(2)).await.unwrap();
        assert_eq!(check(1, 300, &[1, 2]).await, Ok(false));
        assert_eq!(texts(&db, chat).await, ["deleted", "message 5"]);

        db.hide_message(chat, &reference(5)).await.unwrap();
        assert_eq!(check(1, 300, &[5]).await, Ok(false));
        assert_eq!(check(2, 300, &[5]).await, Err(DeleteError::NotAuthor));
        assert_eq!(texts(&db, chat).await, ["deleted"]);
    }

    #[tokio::test]
    async fn a_reply_names_a_message_that_is_still_shown() {
        let db = projection().await;
        let chat = direct();
        message(&db, chat, 1, 1, 100).await;
        assert!(edit(&db, chat, 2, 1, 1, 200).await);
        let check = |target: u8| {
            let db = &db;
            async move { db.check_reply(chat, &reference(target)).await.unwrap() }
        };

        assert_eq!(check(7).await, Err(ReplyError::TargetNotRepliable));
        assert_eq!(check(1).await, Err(ReplyError::NotLatestEdit));
        assert_eq!(check(2).await, Ok(()));

        // A reply to an edit quotes the message the edit belongs to.
        reply(&db, chat, 3, 2).await;
        let replies = |db: &OpProjection| {
            let db = db.clone();
            async move {
                let messages = db.messages(chat).await.unwrap();
                messages.into_iter().map(|m| m.reply_to).collect::<Vec<_>>()
            }
        };
        assert_eq!(replies(&db).await, [None, Some(reference(1))]);

        db.clear_message(chat, &reference(1)).await.unwrap();
        assert_eq!(check(2).await, Err(ReplyError::TargetDeleted));
        assert_eq!(replies(&db).await, [None, None]);
    }

    #[tokio::test]
    async fn pages_go_back_from_the_latest_message() {
        let db = projection().await;
        for n in 1..=4 {
            message(&db, direct(), n, 1, u64::from(n) * 10).await;
        }
        reply(&db, direct(), 5, 1).await;

        let last = db.messages_page(direct(), None, 2).await.unwrap();
        let texts = |page: &MessagesPage| -> Vec<String> {
            let contents = page.messages.iter().flat_map(|m| m.content.clone());
            contents.map(|c| c.message.into_inner()).collect()
        };
        assert_eq!(texts(&last), ["message 4", "message 5"]);
        // The message replied to is on an earlier page.
        assert_eq!(last.messages[1].reply_to, Some(reference(1)));

        let middle = db.messages_page(direct(), last.next, 2).await.unwrap();
        assert_eq!(texts(&middle), ["message 2", "message 3"]);

        let first = db.messages_page(direct(), middle.next, 2).await.unwrap();
        assert_eq!(texts(&first), ["message 1"]);
        assert_eq!(first.next, None);
    }
}
