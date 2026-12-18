use dashchat_utils::SeqNum;
use p2panda::Hash;
use std::collections::BTreeMap;

use super::OpProjection;
use crate::{AckedOp, DeviceId, HashFnId, OpReference, Topic, TopicId};

pub(super) const TABLES: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS chat_log_heads (
        topic_id BLOB NOT NULL,
        author_device_id BLOB NOT NULL,
        seq_num INTEGER NOT NULL,
        op_hash BLOB NOT NULL,
        PRIMARY KEY (topic_id, author_device_id)
    )",
    "CREATE TABLE IF NOT EXISTS message_acks (
        topic_id BLOB NOT NULL,
        acker_device_id BLOB NOT NULL,
        author_device_id BLOB NOT NULL,
        seq_num INTEGER NOT NULL,
        reference BLOB NOT NULL,
        PRIMARY KEY (topic_id, acker_device_id, author_device_id)
    )",
];

impl OpProjection {
    /// Per author of `topic`, the highest operation acked by any device of a
    /// *different* agent (devices with an unknown agent mapping count as
    /// different). This is what drives the "delivered" message status.
    pub async fn delivered_acks(
        &self,
        topic: TopicId,
    ) -> anyhow::Result<BTreeMap<DeviceId, AckedOp>> {
        let rows: Vec<(DeviceId, i64, Vec<u8>)> = sqlx::query_as(
            "
            SELECT ma.author_device_id, ma.seq_num, ma.reference
            FROM message_acks ma
            LEFT JOIN devices acker ON acker.device_id = ma.acker_device_id
            LEFT JOIN devices author ON author.device_id = ma.author_device_id
            WHERE ma.topic_id = ?
              AND (acker.agent_id IS NULL
                   OR author.agent_id IS NULL
                   OR acker.agent_id != author.agent_id)
            ",
        )
        .bind(topic.as_bytes().to_vec())
        .fetch_all(&mut *self.conn().await?)
        .await?;

        let mut acks: BTreeMap<DeviceId, AckedOp> = BTreeMap::new();
        for (author, seq, reference) in rows {
            let acked = AckedOp {
                reference: OpReference::from_bytes(&reference)?,
                seq: SeqNum::try_from(seq)?,
            };
            match acks.entry(author) {
                std::collections::btree_map::Entry::Vacant(e) => {
                    e.insert(acked);
                }
                std::collections::btree_map::Entry::Occupied(mut e) => {
                    if acked.seq > e.get().seq {
                        e.insert(acked);
                    }
                }
            }
        }
        Ok(acks)
    }

    /// The entries a new [`ChatPayload::MessageAck`] authored by `me` should
    /// contain: per author (excluding `me`), the latest processed non-ack chat
    /// operation, but only where it is newer than what `me` has already acked.
    pub async fn ack_delta(
        &self,
        topic: TopicId,
        me: DeviceId,
    ) -> anyhow::Result<BTreeMap<DeviceId, AckedOp>> {
        let rows: Vec<(DeviceId, i64, u8, Vec<u8>)> = sqlx::query_as(
            "
            SELECT h.author_device_id, h.seq_num, r.hash_fn, r.digest
            FROM chat_log_heads h
            JOIN op_references r
              ON r.topic_id = h.topic_id
              AND r.op_hash = h.op_hash
              AND r.hash_fn = ?
            LEFT JOIN message_acks ma
              ON ma.topic_id = h.topic_id
              AND ma.author_device_id = h.author_device_id
              AND ma.acker_device_id = ?
            WHERE h.topic_id = ?
              AND h.author_device_id != ?
              AND (ma.seq_num IS NULL OR h.seq_num > ma.seq_num)
            ",
        )
        .bind(HashFnId::ContentV1 as u8)
        .bind(me)
        .bind(topic.as_bytes().to_vec())
        .bind(me)
        .fetch_all(&mut *self.conn().await?)
        .await?;

        rows.into_iter()
            .map(|(author, seq, hash_fn, digest)| {
                Ok((
                    author,
                    AckedOp {
                        reference: OpReference {
                            hash_fn: HashFnId::try_from(hash_fn)?,
                            digest,
                        },
                        seq: SeqNum::try_from(seq)?,
                    },
                ))
            })
            .collect()
    }

    /// Every topic that has recorded chat log heads, i.e. every chat topic that
    /// may need a [`ChatPayload::MessageAck`] published.
    pub async fn ack_topic_ids(&self) -> anyhow::Result<Vec<TopicId>> {
        let rows: Vec<(Topic<crate::topic::kind::Untyped>,)> =
            sqlx::query_as("SELECT DISTINCT topic_id FROM chat_log_heads")
                .fetch_all(&mut *self.conn().await?)
                .await?;
        Ok(rows.into_iter().map(|(id,)| TopicId::from(id)).collect())
    }

    /// Record the latest processed non-ack chat operation per (topic, author).
    /// Monotonic upsert: an existing row is only replaced by a higher seq_num,
    /// so replays are idempotent.
    pub(super) async fn record_chat_log_head(
        &self,
        topic: TopicId,
        author: DeviceId,
        seq_num: SeqNum,
        op_hash: Hash,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO chat_log_heads (topic_id, author_device_id, seq_num, op_hash)
             VALUES (?, ?, ?, ?)
             ON CONFLICT (topic_id, author_device_id) DO UPDATE SET
                 seq_num = excluded.seq_num,
                 op_hash = excluded.op_hash
             WHERE excluded.seq_num > chat_log_heads.seq_num",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(author)
        .bind(seq_num as i64)
        .bind(op_hash.as_bytes().to_vec())
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    /// Whether an ack by `acker` counts toward "delivered" for ops authored by
    /// `author`: the two devices must not belong to the same agent, with
    /// unknown mappings counting as different — mirroring
    /// [`Self::delivered_acks`].
    pub(super) async fn ack_counts_as_delivered(
        &self,
        acker: DeviceId,
        author: DeviceId,
    ) -> anyhow::Result<bool> {
        let acker_agent = self.lookup_contact_by_device_id(acker).await?;
        let author_agent = self.lookup_contact_by_device_id(author).await?;
        Ok(match (acker_agent, author_agent) {
            (Some(acker_agent), Some(author_agent)) => acker_agent != author_agent,
            _ => true,
        })
    }

    /// Fold one [`ChatPayload::MessageAck`] entry into the per-acker ack map.
    /// Monotonic upsert like [`Self::record_chat_log_head`].
    pub(super) async fn record_message_ack(
        &self,
        topic: TopicId,
        acker: DeviceId,
        author: DeviceId,
        acked: &AckedOp,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO message_acks
                 (topic_id, acker_device_id, author_device_id, seq_num, reference)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT (topic_id, acker_device_id, author_device_id) DO UPDATE SET
                 seq_num = excluded.seq_num,
                 reference = excluded.reference
             WHERE excluded.seq_num > message_acks.seq_num",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(acker)
        .bind(author)
        .bind(acked.seq as i64)
        .bind(acked.reference.to_bytes())
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    /// The seq `acker` has acknowledged of `author`'s log, if any.
    pub(super) async fn recorded_message_ack(
        &self,
        topic: TopicId,
        acker: DeviceId,
        author: DeviceId,
    ) -> anyhow::Result<Option<SeqNum>> {
        let seq: Option<i64> = sqlx::query_scalar(
            "SELECT seq_num FROM message_acks
             WHERE topic_id = ? AND acker_device_id = ? AND author_device_id = ?",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(acker)
        .bind(author)
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        Ok(seq.map(|seq| SeqNum::try_from(seq)).transpose()?)
    }
}
