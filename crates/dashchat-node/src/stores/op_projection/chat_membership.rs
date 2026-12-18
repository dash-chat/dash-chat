//! When this device was a member of each group chat, which decides what of
//! the chat it is shown.

use p2panda::Hash;

use super::OpProjection;
use crate::ChatId;

pub(super) const TABLES: &[&str] = &["CREATE TABLE IF NOT EXISTS chat_my_membership (
        chat_id BLOB NOT NULL,
        op_hash BLOB NOT NULL,
        timestamp INTEGER NOT NULL,
        member BOOLEAN NOT NULL,
        PRIMARY KEY (chat_id, op_hash)
    )"];

/// The moments this device joined and left a chat, oldest first.
pub(super) struct MyMembership(Vec<(u64, bool)>);

impl MyMembership {
    /// Whether something written at `timestamp` is shown. Everything from
    /// before the first change is: a late joiner is given the history, and
    /// only a removal ever starts hiding anything.
    pub(super) fn shows(&self, timestamp: u64) -> bool {
        self.0
            .iter()
            .take_while(|(changed, _)| *changed <= timestamp)
            .last()
            .is_none_or(|(_, member)| *member)
    }
}

impl OpProjection {
    /// Record that the group operation `op_hash` of `chat_id`, written at
    /// `timestamp`, left this device in the chat or out of it. Idempotent.
    pub async fn record_my_membership(
        &self,
        chat_id: ChatId,
        op_hash: Hash,
        timestamp: u64,
        member: bool,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT OR IGNORE INTO chat_my_membership (chat_id, op_hash, timestamp, member)
             VALUES (?, ?, ?, ?)",
        )
        .bind(chat_id.to_vec())
        .bind(op_hash.as_bytes().to_vec())
        .bind(timestamp as i64)
        .bind(member)
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    pub(super) async fn my_membership(&self, chat_id: ChatId) -> anyhow::Result<MyMembership> {
        let rows: Vec<(i64, bool)> = sqlx::query_as(
            "SELECT timestamp, member FROM chat_my_membership
             WHERE chat_id = ? ORDER BY timestamp",
        )
        .bind(chat_id.to_vec())
        .fetch_all(&mut *self.conn().await?)
        .await?;
        Ok(MyMembership(
            rows.into_iter()
                .map(|(timestamp, member)| (timestamp as u64, member))
                .collect(),
        ))
    }
}
