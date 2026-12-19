//! What the blob side needs to know about chats: the media their messages
//! name, and who has written in each.

use std::collections::BTreeSet;

use p2panda::Hash;

use super::OpProjection;
use crate::{DeviceId, MediaBundle, Topic, TopicId, topic::kind};

pub(super) const TABLES: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS chat_media (
        op_hash BLOB PRIMARY KEY,
        topic_id BLOB NOT NULL,
        media BLOB NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS chat_authors (
        topic_id BLOB NOT NULL,
        device_id BLOB NOT NULL,
        PRIMARY KEY (topic_id, device_id)
    )",
];

impl OpProjection {
    /// The media of every message we fetch media for, with the topic each
    /// message belongs to.
    pub async fn media(&self) -> anyhow::Result<Vec<(TopicId, MediaBundle)>> {
        let rows: Vec<(Topic<kind::Untyped>, Vec<u8>)> =
            sqlx::query_as("SELECT topic_id, media FROM chat_media")
                .fetch_all(&mut *self.conn().await?)
                .await?;
        rows.into_iter()
            .map(|(topic, media)| {
                Ok((
                    TopicId::from(topic),
                    p2panda_core::cbor::decode_cbor(&media[..])?,
                ))
            })
            .collect()
    }

    pub(super) async fn record_media(
        &self,
        topic: TopicId,
        op: Hash,
        media: &MediaBundle,
    ) -> anyhow::Result<()> {
        sqlx::query("INSERT OR IGNORE INTO chat_media (op_hash, topic_id, media) VALUES (?, ?, ?)")
            .bind(op.as_bytes().to_vec())
            .bind(topic.as_bytes().to_vec())
            .bind(p2panda_core::cbor::encode_cbor(media)?)
            .execute(&mut *self.conn().await?)
            .await?;
        Ok(())
    }

    pub(super) async fn remove_media(&self, ops: &BTreeSet<Hash>) -> anyhow::Result<()> {
        for op in ops {
            sqlx::query("DELETE FROM chat_media WHERE op_hash = ?")
                .bind(op.as_bytes().to_vec())
                .execute(&mut *self.conn().await?)
                .await?;
        }
        Ok(())
    }

    /// The devices that have written in the chat `topic`.
    pub async fn chat_authors(&self, topic: TopicId) -> anyhow::Result<Vec<DeviceId>> {
        let rows: Vec<(DeviceId,)> =
            sqlx::query_as("SELECT device_id FROM chat_authors WHERE topic_id = ?")
                .bind(topic.as_bytes().to_vec())
                .fetch_all(&mut *self.conn().await?)
                .await?;
        Ok(rows.into_iter().map(|(device,)| device).collect())
    }

    pub(super) async fn record_chat_author(
        &self,
        topic: TopicId,
        author: DeviceId,
    ) -> anyhow::Result<()> {
        sqlx::query("INSERT OR IGNORE INTO chat_authors (topic_id, device_id) VALUES (?, ?)")
            .bind(topic.as_bytes().to_vec())
            .bind(author)
            .execute(&mut *self.conn().await?)
            .await?;
        Ok(())
    }
}
