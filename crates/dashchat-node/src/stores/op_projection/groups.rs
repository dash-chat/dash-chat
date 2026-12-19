use super::OpProjection;
use crate::{ChatId, GroupInfo, Topic, TopicId};
use dashchat_utils::SeqNum;

pub(super) const TABLES: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS group_chats (
        chat_id BLOB NOT NULL PRIMARY KEY
    )",
    "CREATE TABLE IF NOT EXISTS group_infos (
        topic_id BLOB NOT NULL PRIMARY KEY,
        info BLOB NOT NULL,
        timestamp INTEGER NOT NULL,
        seq_num INTEGER NOT NULL
    )",
];

impl OpProjection {
    pub async fn get_group_chat_ids(&self) -> anyhow::Result<Vec<ChatId>> {
        let rows: Vec<(Topic<crate::topic::kind::Untyped>,)> =
            sqlx::query_as("SELECT chat_id FROM group_chats")
                .fetch_all(&mut *self.conn().await?)
                .await?;
        Ok(rows
            .into_iter()
            .map(|(id,)| ChatId::from_topic_id(TopicId::from(id)))
            .collect())
    }

    pub(crate) async fn mark_group_as_group_chat(&self, chat_id: ChatId) -> anyhow::Result<()> {
        sqlx::query("INSERT OR IGNORE INTO group_chats (chat_id) VALUES (?)")
            .bind(chat_id.to_vec())
            .execute(&mut *self.conn().await?)
            .await?;
        Ok(())
    }

    pub async fn is_group_chat(&self, chat_id: ChatId) -> anyhow::Result<bool> {
        let row: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM group_chats WHERE chat_id = ?")
            .bind(chat_id.to_vec())
            .fetch_optional(&mut *self.conn().await?)
            .await?;
        Ok(row.is_some())
    }

    /// The latest info written in the group chat `topic`, by timestamp and
    /// then by its place in its author's log.
    pub async fn group_info(&self, topic: TopicId) -> anyhow::Result<Option<GroupInfo>> {
        let row: Option<(Vec<u8>,)> =
            sqlx::query_as("SELECT info FROM group_infos WHERE topic_id = ?")
                .bind(topic.as_bytes().to_vec())
                .fetch_optional(&mut *self.conn().await?)
                .await?;
        Ok(row
            .map(|(info,)| p2panda_core::cbor::decode_cbor(&info[..]))
            .transpose()?)
    }

    pub(super) async fn record_group_info(
        &self,
        topic: TopicId,
        info: &GroupInfo,
        timestamp: u64,
        seq_num: SeqNum,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO group_infos (topic_id, info, timestamp, seq_num) VALUES (?, ?, ?, ?)
             ON CONFLICT (topic_id) DO UPDATE SET
                info = excluded.info, timestamp = excluded.timestamp, seq_num = excluded.seq_num
             WHERE (excluded.timestamp, excluded.seq_num) > (timestamp, seq_num)",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(p2panda_core::cbor::encode_cbor(info)?)
        .bind(timestamp as i64)
        .bind(seq_num as i64)
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }
}
