//! The edits of each message, validated as they are reduced.

use p2panda::Hash;
use serde::{Deserialize, Serialize};

use super::chat_messages::chat_key;
use super::{OpProjection, hash_from_db};
use crate::EDIT_WINDOW_MICROS;
use crate::{ChatRef, DeviceId, EditError, OpReference};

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
    /// Check an edit of `target` in `chat` by `editor` at `timestamp`: the
    /// target is a message that still has its content, or a valid edit of
    /// one; the editor wrote that message; the target is not edited already;
    /// the edit falls within [`EDIT_WINDOW_MICROS`] of the message. Returns
    /// the message at the root of the chain.
    pub async fn check_edit(
        &self,
        chat: ChatRef,
        target: &OpReference,
        editor: DeviceId,
        timestamp: u64,
    ) -> anyhow::Result<Result<OpReference, EditError>> {
        let (kind, key) = chat_key(chat);
        let root = self.message_root(chat, target).await?;
        let message: Option<(DeviceId, i64, bool)> = sqlx::query_as(
            "SELECT author, timestamp, content IS NOT NULL FROM chat_messages
             WHERE chat_kind = ? AND chat_key = ? AND hash_fn = ? AND digest = ?",
        )
        .bind(kind)
        .bind(key.clone())
        .bind(root.hash_fn as u8)
        .bind(&root.digest)
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        let Some((author, message_timestamp, has_content)) = message else {
            return Ok(Err(EditError::TargetNotEditable));
        };
        if !has_content {
            return Ok(Err(EditError::TargetNotFound));
        }
        if author != editor {
            return Ok(Err(EditError::NotAuthor));
        }
        if self.is_edited(chat, target).await? {
            return Ok(Err(EditError::AlreadyEdited));
        }
        if timestamp.saturating_sub(message_timestamp as u64) > EDIT_WINDOW_MICROS {
            return Ok(Err(EditError::WindowExpired));
        }
        Ok(Ok(root))
    }

    /// The message whose edit chain `reference` belongs to in `chat`:
    /// `reference` itself unless it names a valid edit.
    pub async fn message_root(
        &self,
        chat: ChatRef,
        reference: &OpReference,
    ) -> anyhow::Result<OpReference> {
        let (kind, key) = chat_key(chat);
        let root: Option<(Vec<u8>,)> = sqlx::query_as(
            "SELECT root FROM chat_message_edits
             WHERE chat_kind = ? AND chat_key = ? AND hash_fn = ? AND digest = ?",
        )
        .bind(kind)
        .bind(key)
        .bind(reference.hash_fn as u8)
        .bind(&reference.digest)
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        match root {
            Some((root,)) => OpReference::from_bytes(&root),
            None => Ok(reference.clone()),
        }
    }

    /// Whether a valid edit of `target` is held in `chat`.
    pub(super) async fn is_edited(
        &self,
        chat: ChatRef,
        target: &OpReference,
    ) -> anyhow::Result<bool> {
        let (kind, key) = chat_key(chat);
        let edit: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM chat_message_edits
             WHERE chat_kind = ? AND chat_key = ? AND target = ?",
        )
        .bind(kind)
        .bind(key)
        .bind(target.to_bytes())
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        Ok(edit.is_some())
    }

    /// Record `edit` if [`Self::check_edit`] accepts it. Returns whether the
    /// edit is held afterwards. Idempotent.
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

        let root = match self
            .check_edit(chat, edit.target, edit.editor, edit.timestamp)
            .await?
        {
            Ok(root) => root,
            Err(err) => {
                tracing::warn!(?err, "ignoring an invalid edit");
                return Ok(false);
            }
        };
        let target = edit.target.to_bytes();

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
