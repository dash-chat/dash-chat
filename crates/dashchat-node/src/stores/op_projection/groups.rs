use super::OpProjection;
use crate::{ChatId, Topic, TopicId};

pub(super) const TABLES: &[&str] = &["CREATE TABLE IF NOT EXISTS group_chats (
        chat_id BLOB NOT NULL PRIMARY KEY
    )"];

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

    pub(super) async fn mark_group_as_group_chat(&self, chat_id: ChatId) -> anyhow::Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT OR IGNORE INTO group_chats (chat_id) VALUES (?)")
            .bind(chat_id.to_vec())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn is_group_chat(&self, chat_id: ChatId) -> anyhow::Result<bool> {
        let row: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM group_chats WHERE chat_id = ?")
            .bind(chat_id.to_vec())
            .fetch_optional(&mut *self.conn().await?)
            .await?;
        Ok(row.is_some())
    }
}
