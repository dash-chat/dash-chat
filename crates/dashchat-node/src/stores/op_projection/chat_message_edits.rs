//! The edits of each message, validated as they are reduced.

use p2panda::Hash;
use serde::{Deserialize, Serialize};

use super::chat_messages::chat_key;
use super::{OpProjection, hash_from_db};
use crate::EDIT_WINDOW_MICROS;
use crate::{ChatRef, DeviceId, OpReference};

pub(super) const TABLES: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS chat_message_edits (
        chat_kind INTEGER NOT NULL,
        chat_key BLOB NOT NULL,
        hash_fn INTEGER NOT NULL,
        digest BLOB NOT NULL,
        target BLOB NOT NULL,
        root BLOB NOT NULL,
        op_hash BLOB NOT NULL,
        timestamp INTEGER NOT NULL,
        text TEXT NOT NULL,
        PRIMARY KEY (chat_kind, chat_key, hash_fn, digest)
    )",
    "CREATE UNIQUE INDEX IF NOT EXISTS chat_message_edits_by_target
        ON chat_message_edits (chat_kind, chat_key, target)",
];

/// One valid edit of a message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditView {
    pub reference: OpReference,
    pub hash: Hash,
    pub timestamp: u64,
    pub text: String,
}

/// An edit as it is reduced, before it is known to be valid.
pub(super) struct EditOp<'a> {
    pub reference: &'a OpReference,
    pub target: &'a OpReference,
    pub hash: Hash,
    pub editor: DeviceId,
    pub timestamp: u64,
    pub text: String,
}

impl OpProjection {
    /// Record `edit` if it is valid: its target is a message of `chat` or a
    /// valid edit of one, written by the editor and not edited already, and
    /// the edit falls within the edit window of the message. Returns whether
    /// the edit is held afterwards. Idempotent.
    pub(super) async fn add_edit(&self, chat: ChatRef, edit: EditOp<'_>) -> anyhow::Result<bool> {
        let (kind, key) = chat_key(chat);
        let held: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM chat_message_edits
             WHERE chat_kind = ? AND chat_key = ? AND hash_fn = ? AND digest = ?",
        )
        .bind(kind)
        .bind(key.clone())
        .bind(edit.reference.hash_fn as u8)
        .bind(&edit.reference.digest)
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        if held.is_some() {
            return Ok(true);
        }

        let target = edit.target.to_bytes();
        let edited_root: Option<(Vec<u8>,)> = sqlx::query_as(
            "SELECT root FROM chat_message_edits
             WHERE chat_kind = ? AND chat_key = ? AND hash_fn = ? AND digest = ?",
        )
        .bind(kind)
        .bind(key.clone())
        .bind(edit.target.hash_fn as u8)
        .bind(&edit.target.digest)
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        let root = match edited_root {
            Some((root,)) => OpReference::from_bytes(&root)?,
            None => edit.target.clone(),
        };
        let message: Option<(DeviceId, i64)> = sqlx::query_as(
            "SELECT author, timestamp FROM chat_messages
             WHERE chat_kind = ? AND chat_key = ? AND hash_fn = ? AND digest = ?
               AND content IS NOT NULL",
        )
        .bind(kind)
        .bind(key.clone())
        .bind(root.hash_fn as u8)
        .bind(&root.digest)
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        let Some((author, message_timestamp)) = message else {
            tracing::warn!("ignoring an edit of an unknown message");
            return Ok(false);
        };
        if author != edit.editor {
            tracing::warn!("ignoring an edit of someone else's message");
            return Ok(false);
        }
        if edit.timestamp.saturating_sub(message_timestamp as u64) > EDIT_WINDOW_MICROS {
            tracing::warn!("ignoring an edit made after the edit window");
            return Ok(false);
        }

        // The unique index on the target keeps the first edit of a target.
        let inserted = sqlx::query(
            "INSERT OR IGNORE INTO chat_message_edits
             (chat_kind, chat_key, hash_fn, digest, target, root, op_hash, timestamp, text)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(kind)
        .bind(key)
        .bind(edit.reference.hash_fn as u8)
        .bind(&edit.reference.digest)
        .bind(target)
        .bind(root.to_bytes())
        .bind(edit.hash.as_bytes().to_vec())
        .bind(edit.timestamp as i64)
        .bind(edit.text)
        .execute(&mut *self.conn().await?)
        .await?
        .rows_affected();
        if inserted == 0 {
            tracing::warn!("ignoring a second edit of the same target");
        }
        Ok(inserted == 1)
    }

    /// The valid edits of the message `root` names in `chat`, oldest first.
    pub(super) async fn edits_of(
        &self,
        chat: ChatRef,
        root: &OpReference,
    ) -> anyhow::Result<Vec<EditView>> {
        let (kind, key) = chat_key(chat);
        let rows: Vec<(u8, Vec<u8>, Vec<u8>, Vec<u8>, i64, String)> = sqlx::query_as(
            "SELECT hash_fn, digest, target, op_hash, timestamp, text FROM chat_message_edits
             WHERE chat_kind = ? AND chat_key = ? AND root = ?",
        )
        .bind(kind)
        .bind(key)
        .bind(root.to_bytes())
        .fetch_all(&mut *self.conn().await?)
        .await?;
        let mut by_target = std::collections::BTreeMap::new();
        for (hash_fn, digest, target, op_hash, timestamp, text) in rows {
            let edit = EditView {
                reference: OpReference {
                    hash_fn: serde_json::from_value(hash_fn.into())?,
                    digest,
                },
                hash: hash_from_db(op_hash)?,
                timestamp: timestamp as u64,
                text,
            };
            by_target.insert(target, edit);
        }
        let mut chain = Vec::new();
        let mut current = root.to_bytes();
        while let Some(edit) = by_target.remove(&current) {
            current = edit.reference.to_bytes();
            chain.push(edit);
        }
        Ok(chain)
    }

    /// Drop the edit `reference` names in `chat`.
    pub(super) async fn remove_edit(
        &self,
        chat: ChatRef,
        reference: &OpReference,
    ) -> anyhow::Result<()> {
        let (kind, key) = chat_key(chat);
        sqlx::query(
            "DELETE FROM chat_message_edits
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

    /// Drop every edit of the message `root` names in `chat`.
    pub(super) async fn remove_edits_of(
        &self,
        chat: ChatRef,
        root: &OpReference,
    ) -> anyhow::Result<()> {
        let (kind, key) = chat_key(chat);
        sqlx::query(
            "DELETE FROM chat_message_edits WHERE chat_kind = ? AND chat_key = ? AND root = ?",
        )
        .bind(kind)
        .bind(key)
        .bind(root.to_bytes())
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }
}
