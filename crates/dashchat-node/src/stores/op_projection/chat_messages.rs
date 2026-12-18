//! The messages of each chat, as the frontend shows them.

use serde::{Deserialize, Serialize};

use super::OpProjection;
use crate::{ChatMessageContent, ChatRef, DeviceId, OpReference};

pub(super) const TABLES: &[&str] = &["CREATE TABLE IF NOT EXISTS chat_messages (
        chat_kind INTEGER NOT NULL,
        chat_key BLOB NOT NULL,
        hash_fn INTEGER NOT NULL,
        digest BLOB NOT NULL,
        author BLOB NOT NULL,
        timestamp INTEGER NOT NULL,
        lamport INTEGER NOT NULL,
        content BLOB,
        PRIMARY KEY (chat_kind, chat_key, hash_fn, digest)
    )"];

/// A message of a chat. Its reference is the same in every log the message
/// was published to, so a message replayed from a preaccept log into the
/// chat's space is one message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageView {
    pub reference: OpReference,
    pub author: DeviceId,
    pub timestamp: u64,
    pub lamport: u64,
    /// Absent once the message was deleted for everyone.
    pub content: Option<ChatMessageContent>,
}

fn chat_key(chat: ChatRef) -> (u8, Vec<u8>) {
    match chat {
        ChatRef::Direct(peer) => (0, peer.as_bytes().to_vec()),
        ChatRef::Group(chat_id) => (1, chat_id.to_vec()),
    }
}

impl OpProjection {
    /// The messages of `chat`, by lamport, then timestamp, then author.
    pub async fn messages(&self, chat: ChatRef) -> anyhow::Result<Vec<MessageView>> {
        let (kind, key) = chat_key(chat);
        let rows: Vec<(u8, Vec<u8>, DeviceId, i64, i64, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT hash_fn, digest, author, timestamp, lamport, content FROM chat_messages
             WHERE chat_kind = ? AND chat_key = ?
             ORDER BY lamport, timestamp, author",
        )
        .bind(kind)
        .bind(key)
        .fetch_all(&mut *self.conn().await?)
        .await?;
        rows.into_iter()
            .map(|(hash_fn, digest, author, timestamp, lamport, content)| {
                Ok(MessageView {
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
            })
            .collect()
    }

    /// Idempotent: a message already held under `reference` is kept.
    pub(super) async fn add_message(
        &self,
        chat: ChatRef,
        reference: &OpReference,
        author: DeviceId,
        timestamp: u64,
        content: &ChatMessageContent,
    ) -> anyhow::Result<()> {
        let (kind, key) = chat_key(chat);
        sqlx::query(
            "INSERT OR IGNORE INTO chat_messages
             (chat_kind, chat_key, hash_fn, digest, author, timestamp, lamport, content)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(kind)
        .bind(key)
        .bind(reference.hash_fn as u8)
        .bind(&reference.digest)
        .bind(author)
        .bind(timestamp as i64)
        .bind(content.lamport as i64)
        .bind(p2panda_core::cbor::encode_cbor(content)?)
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
            "UPDATE chat_messages SET content = NULL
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

    /// Remove the message `reference` names in `chat`: it was deleted for us.
    pub(super) async fn remove_message(
        &self,
        chat: ChatRef,
        reference: &OpReference,
    ) -> anyhow::Result<()> {
        let (kind, key) = chat_key(chat);
        sqlx::query(
            "DELETE FROM chat_messages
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
}
