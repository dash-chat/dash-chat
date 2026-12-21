use aliased::Aliasing;
use dashchat_utils::SeqNum;
use p2panda::Hash;
use p2panda::operation::Header;
use p2panda::streams::ProcessedOperation;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::collections::HashMap;

use super::{BadUseOfNode, OpProjection, ProjectionError, hash_from_db, operation_timestamp};
use crate::{
    ChatId, ChatPayload, DeleteCandidate, DeviceId, HashFnId, OpReference, Payload,
    SystemNotification, TopicId, forward_edit_closure,
};

pub(super) const MAX_LAMPORT: u64 = (1 << 53) - 1;

/// Why an operation was tombstoned.
//
// TODO: ACID: The tombstone state for `DeletedForMe` is actually required for
// full reconstruction of the OpProjection, because when operations are dropped,
// there is nothing left to establish the edit chain and to know to transitively
// tombstone new Edits that may come in. This means that purging the OpProjection
// and replaying the operation streams is not sufficient to restore the OpProjection.
// Possible solutions include:
// - Storing EditMessage references on the Header as a custom extension (requires p2panda support)
// - Persisting either edit chains or tombstones in a non-purgable store so that it can be used for projection reconstruction
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TombstoneReason {
    DeletedForEveryone,
    DeletedForMe,
}

impl TombstoneReason {
    pub(super) fn to_db(self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .expect("TombstoneReason serializes to a string")
    }

    pub(super) fn from_db(value: &str) -> anyhow::Result<Self> {
        Ok(serde_json::from_value(serde_json::Value::String(
            value.to_owned(),
        ))?)
    }
}

pub(super) const TABLES: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS reference_tombstones (
        hash_fn INTEGER NOT NULL,
        digest BLOB NOT NULL,
        reason TEXT NOT NULL,
        PRIMARY KEY (hash_fn, digest)
    )",
    "CREATE TABLE IF NOT EXISTS chat_lamports (
        topic_id BLOB NOT NULL PRIMARY KEY,
        lamport INTEGER NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS op_references (
        topic_id BLOB NOT NULL,
        op_hash BLOB NOT NULL,
        hash_fn INTEGER NOT NULL,
        digest BLOB NOT NULL,
        seq_num INTEGER NOT NULL,
        preaccept BOOLEAN NOT NULL DEFAULT FALSE,
        PRIMARY KEY (topic_id, op_hash, hash_fn)
    )",
    "CREATE INDEX IF NOT EXISTS op_references_by_digest
        ON op_references (topic_id, hash_fn, digest)",
    "CREATE INDEX IF NOT EXISTS op_references_by_digest_in_any_topic
        ON op_references (hash_fn, digest)",
];

impl OpProjection {
    pub async fn is_tombstoned(&self, topic: TopicId, op_hash: Hash) -> anyhow::Result<bool> {
        Ok(self.tombstone_reason(topic, op_hash).await?.is_some())
    }

    pub async fn tombstoned_hashes(&self, topic: TopicId) -> anyhow::Result<BTreeSet<Hash>> {
        Ok(self.tombstones(topic).await?.into_keys().collect())
    }

    /// The reason `op_hash` was tombstoned, or `None` if it isn't. A
    /// tombstone is stored against an operation's reference, so it applies
    /// to every copy of the operation, including copies processed later.
    pub async fn tombstone_reason(
        &self,
        topic: TopicId,
        op_hash: Hash,
    ) -> anyhow::Result<Option<TombstoneReason>> {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT t.reason FROM op_references r
             JOIN reference_tombstones t ON t.hash_fn = r.hash_fn AND t.digest = r.digest
             WHERE r.topic_id = ? AND r.op_hash = ?",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(op_hash.as_bytes().to_vec())
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        row.map(|(reason,)| TombstoneReason::from_db(&reason))
            .transpose()
    }

    /// Every tombstoned operation processed in `topic`, paired with its
    /// reason. The frontend uses this to drop delete-for-me messages (and
    /// their edits) from view while keeping the delete-for-everyone
    /// placeholders.
    pub async fn tombstones(
        &self,
        topic: TopicId,
    ) -> anyhow::Result<HashMap<Hash, TombstoneReason>> {
        let rows: Vec<(Vec<u8>, String)> = sqlx::query_as(
            "SELECT r.op_hash, t.reason FROM op_references r
             JOIN reference_tombstones t ON t.hash_fn = r.hash_fn AND t.digest = r.digest
             WHERE r.topic_id = ?",
        )
        .bind(topic.as_bytes().to_vec())
        .fetch_all(&mut *self.conn().await?)
        .await?;
        rows.into_iter()
            .map(|(bytes, reason)| Ok((hash_from_db(bytes)?, TombstoneReason::from_db(&reason)?)))
            .collect()
    }

    /// The reference `hash_fn` produces for an operation processed in `topic`.
    pub async fn op_reference(
        &self,
        topic: TopicId,
        op_hash: Hash,
        hash_fn: HashFnId,
    ) -> anyhow::Result<Option<OpReference>> {
        let row: Option<(Vec<u8>,)> = sqlx::query_as(
            "SELECT digest FROM op_references WHERE topic_id = ? AND op_hash = ? AND hash_fn = ?",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(op_hash.as_bytes().to_vec())
        .bind(hash_fn as u8)
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        Ok(row.map(|(digest,)| OpReference { hash_fn, digest }))
    }

    /// Every reference recorded in `topic` with the operation it was recorded
    /// for, the operations sharing a reference in the order
    /// [`Self::resolve_op_reference`] returns them.
    pub async fn op_references(&self, topic: TopicId) -> anyhow::Result<Vec<(Hash, OpReference)>> {
        let rows: Vec<(Vec<u8>, u8, Vec<u8>)> = sqlx::query_as(
            "SELECT op_hash, hash_fn, digest FROM op_references
             WHERE topic_id = ?
             ORDER BY preaccept, seq_num, op_hash",
        )
        .bind(topic.as_bytes().to_vec())
        .fetch_all(&mut *self.conn().await?)
        .await?;
        rows.into_iter()
            .map(|(op_hash, hash_fn, digest)| {
                let hash_fn = serde_json::from_value(hash_fn.into())?;
                Ok((hash_from_db(op_hash)?, OpReference { hash_fn, digest }))
            })
            .collect()
    }

    /// Every operation processed in `topic` that `reference` names: those in
    /// the topic's own logs first, in the order their author published them,
    /// then those in preaccept logs. More than one when the same operation
    /// was published into the topic repeatedly.
    pub async fn resolve_op_reference(
        &self,
        topic: TopicId,
        reference: &OpReference,
    ) -> anyhow::Result<Vec<Hash>> {
        let rows: Vec<(Vec<u8>,)> = sqlx::query_as(
            "SELECT op_hash FROM op_references
             WHERE topic_id = ? AND hash_fn = ? AND digest = ?
             ORDER BY preaccept, seq_num, op_hash",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(reference.hash_fn as u8)
        .bind(reference.digest.clone())
        .fetch_all(&mut *self.conn().await?)
        .await?;
        rows.into_iter()
            .map(|(bytes,)| hash_from_db(bytes))
            .collect()
    }

    /// Whether we processed `op_hash` as an operation of `topic`. Every
    /// operation we process gets a row in `op_references`, which holds the
    /// reference that other operations name it by.
    pub async fn was_processed_in(&self, topic: TopicId, op_hash: Hash) -> anyhow::Result<bool> {
        let row: Option<(i64,)> =
            sqlx::query_as("SELECT 1 FROM op_references WHERE topic_id = ? AND op_hash = ?")
                .bind(topic.as_bytes().to_vec())
                .bind(op_hash.as_bytes().to_vec())
                .fetch_optional(&mut *self.conn().await?)
                .await?;
        Ok(row.is_some())
    }

    pub async fn is_deleted_for_everyone(&self, op_hash: Hash) -> anyhow::Result<bool> {
        let row: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM op_references r
             JOIN reference_tombstones t ON t.hash_fn = r.hash_fn AND t.digest = r.digest
             WHERE r.op_hash = ? AND t.reason = ?",
        )
        .bind(op_hash.as_bytes().to_vec())
        .bind(TombstoneReason::DeletedForEveryone.to_db())
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        Ok(row.is_some())
    }

    /// Whether the operation `reference` names was processed in a log of
    /// `space` itself, not only in a preaccept log.
    pub async fn is_in_space(
        &self,
        space: ChatId,
        reference: &OpReference,
    ) -> anyhow::Result<bool> {
        let row: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM op_references
             WHERE topic_id = ? AND hash_fn = ? AND digest = ? AND NOT preaccept",
        )
        .bind(space.to_vec())
        .bind(reference.hash_fn as u8)
        .bind(reference.digest.clone())
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        Ok(row.is_some())
    }

    pub(super) fn enforce_lamport_bound(
        payload: Option<&ChatPayload>,
    ) -> Result<(), ProjectionError> {
        if let Some(ChatPayload::Message(message)) = payload
            && message.lamport >= MAX_LAMPORT
        {
            return Err(ProjectionError::invalid(format!(
                "lamport {} is not below {MAX_LAMPORT}",
                message.lamport
            )));
        }
        Ok(())
    }

    /// The operations a delete names: the first copy of each target for
    /// validating the delete, and every copy of them for tombstoning.
    /// Unresolved targets are ones we never read (not synced yet, or synced
    /// without a readable payload), and such a delete can't be validated.
    //
    // TODO: A delete processed before its target is dropped for good. This is
    // only applicable for cross-device deletes, and is fixed once we have
    // custom processors for partial ordering.
    //
    // Validating one copy covers them all: a `ContentV1` digest includes the
    // author, so every copy is by the author that copy was checked for.
    pub(super) async fn resolve_delete_targets(
        &self,
        topic: TopicId,
        targets: &BTreeSet<OpReference>,
    ) -> Result<(BTreeSet<Hash>, BTreeSet<Hash>), ProjectionError> {
        let mut canonical = BTreeSet::new();
        let mut copies = BTreeSet::new();
        for target in targets {
            let resolved = self.resolve_op_reference(topic, target).await?;
            let Some(first) = resolved.first() else {
                return Err(ProjectionError::invalid(format!(
                    "delete references an unknown operation: {target:?}"
                )));
            };
            canonical.insert(*first);
            copies.extend(resolved);
        }
        Ok((canonical, copies))
    }

    /// The first tombstoned operation `reference` names in `topic`, if any.
    pub(super) async fn tombstoned_copy(
        &self,
        topic: TopicId,
        reference: &OpReference,
    ) -> anyhow::Result<Option<(Hash, TombstoneReason)>> {
        for hash in self.resolve_op_reference(topic, reference).await? {
            if let Some(reason) = self.tombstone_reason(topic, hash).await? {
                return Ok(Some((hash, reason)));
            }
        }
        Ok(None)
    }

    /// Check a delete for everyone against its targets. Returns whether
    /// there is anything left for it to delete: `false` when every target
    /// is tombstoned already.
    pub(super) async fn validate_delete(
        &self,
        topic: TopicId,
        header: &Header,
        payload: &BTreeSet<Hash>,
        node: BadUseOfNode,
    ) -> Result<bool, ProjectionError> {
        let hash = header.hash();
        let author = DeviceId::from(header.verifying_key);

        // Authorship: a delete may only tombstone operations authored by the
        // same agent as the deleter. Check every *target* op, not the delete
        // op itself. A target whose body is gone since we recorded its
        // reference still carries the author's key in its header.
        //
        // TODO: Needs to be multi-device aware
        for target in payload.iter() {
            let Some(target_op) = node.op_store.get_operation(target).await? else {
                continue;
            };
            let target_device = DeviceId::from(target_op.header.verifying_key);
            if target_device != author {
                tracing::warn!(op = ?hash.aliased(), target = ?target.aliased(), "delete references another author's operation; skipping");
                return Err(ProjectionError::invalid(format!(
                    "delete references another author's operation: {:?} != {:?}",
                    target_device.aliased(),
                    author.aliased()
                )));
            }
        }

        // Nothing is left to delete when every target is tombstoned already,
        // whether it was deleted for everyone or only for us. That is the case
        // for a copy of a delete we applied before, like one from a preaccept
        // log that was published again into the space. The targets' bodies
        // are gone, so the checks below could not run anyway.
        let mut all_tombstoned = !payload.is_empty();
        for target in payload.iter() {
            all_tombstoned &= self.is_tombstoned(topic, *target).await?;
        }
        if all_tombstoned {
            return Ok(false);
        }

        let chat_id = ChatId::from_topic_id(topic);
        let valid_ops = node.valid_chat_ops(chat_id).await?;
        let delete_ts: u64 = header.extensions.timestamp().into();
        if let Err(err) = (DeleteCandidate {
            hashes: payload.clone(),
            deleter: author,
            delete_timestamp: delete_ts,
            self_hash: Some(hash),
        })
        .validate(&valid_ops)
        {
            tracing::warn!(?err, op = ?hash.aliased(), "ignoring invalid delete message");
            return Err(ProjectionError::invalid(format!(
                "invalid delete message: {err}"
            )));
        }

        Ok(true)
    }

    /// Tombstone every operation `message` names and their entire current
    /// edit chains in `chat_id` with [`TombstoneReason::DeletedForMe`],
    /// returning the hashes tombstoned so callers can notify the frontend of
    /// all of them (not just the named ones).
    pub(super) async fn tombstone_message_for_me(
        &self,
        chat_id: ChatId,
        message: &OpReference,
        node: BadUseOfNode,
    ) -> anyhow::Result<BTreeSet<Hash>> {
        let chat_topic: TopicId = chat_id.into();
        let valid_ops = node.valid_chat_ops(chat_id).await?;

        let mut hashes = BTreeSet::new();
        for root in self.resolve_op_reference(chat_topic, message).await? {
            hashes.extend(forward_edit_closure(&valid_ops, root));
        }
        // Tombstone the message itself by its reference as well, so that a
        // copy of it that we have not processed yet is covered too.
        self.add_reference_tombstone(message, TombstoneReason::DeletedForMe)
            .await?;
        for hash in &hashes {
            self.add_tombstone(chat_topic, *hash, TombstoneReason::DeletedForMe)
                .await?;
        }
        Ok(hashes)
    }

    pub(super) async fn record_op_reference(
        &self,
        topic: TopicId,
        operation: &ProcessedOperation<Payload>,
        plaintext: &[u8],
        preaccept: bool,
    ) -> anyhow::Result<OpReference> {
        let reference = OpReference::content_v1(
            DeviceId::from(operation.author()),
            operation_timestamp(operation),
            plaintext,
        );
        self.add_op_reference(
            topic,
            operation.id(),
            reference.clone(),
            operation.processed().header().seq_num,
            preaccept,
        )
        .await?;
        Ok(reference)
    }

    /// Idempotent, so replays are harmless.
    pub(super) async fn add_op_reference(
        &self,
        topic: TopicId,
        op_hash: Hash,
        reference: OpReference,
        seq_num: SeqNum,
        preaccept: bool,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT OR IGNORE INTO op_references (topic_id, op_hash, hash_fn, digest, seq_num, preaccept)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(op_hash.as_bytes().to_vec())
        .bind(reference.hash_fn as u8)
        .bind(reference.digest)
        .bind(seq_num as i64)
        .bind(preaccept)
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    /// The notification that tells the frontend an operation was already
    /// tombstoned when we processed it, if it was. This happens for a copy of
    /// a message that was deleted earlier, such as one deleted from a
    /// preaccept log whose author then publishes it again into the space.
    pub(super) async fn tombstone_notice(
        &self,
        topic: TopicId,
        op_hash: Hash,
    ) -> anyhow::Result<Option<SystemNotification>> {
        let reason = self.tombstone_reason(topic, op_hash).await?;
        let chat = self.chat_ref(ChatId::from_topic_id(topic)).await?;
        Ok(reason.map(|reason| SystemNotification::Tombstones {
            chat,
            hashes: BTreeSet::from_iter([op_hash]),
            reason,
        }))
    }

    /// Record a processed message's lamport counter into the per-topic
    /// maximum. Monotonic upsert like [`Self::record_chat_log_head`], so
    /// replays are idempotent.
    pub(super) async fn record_chat_lamport(
        &self,
        topic: TopicId,
        lamport: u64,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO chat_lamports (topic_id, lamport)
             VALUES (?, ?)
             ON CONFLICT (topic_id) DO UPDATE SET
                 lamport = excluded.lamport
             WHERE excluded.lamport > chat_lamports.lamport",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(i64::try_from(lamport)?)
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    /// The highest message lamport processed in this topic, or 0 when none
    /// carried one (see `ChatMessageContent::lamport`).
    pub async fn max_chat_lamport(&self, topic: TopicId) -> anyhow::Result<u64> {
        let lamport: Option<i64> =
            sqlx::query_scalar("SELECT lamport FROM chat_lamports WHERE topic_id = ?")
                .bind(topic.as_bytes().to_vec())
                .fetch_optional(&mut *self.conn().await?)
                .await?;
        Ok(lamport.map(u64::try_from).transpose()?.unwrap_or(0))
    }

    /// Tombstone every copy of the operation that `reference` names,
    /// including copies we have not processed yet.
    ///
    /// Reasons are first-write-wins, with one deliberate
    /// exception: a `DeletedForMe` upgrades an existing `DeletedForEveryone` (so
    /// a message I deleted for myself vanishes even when it's also deleted for
    /// everyone). Every other combination keeps the existing reason.
    pub(super) async fn add_reference_tombstone(
        &self,
        reference: &OpReference,
        reason: TombstoneReason,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO reference_tombstones (hash_fn, digest, reason) VALUES (?, ?, ?)
             ON CONFLICT(hash_fn, digest) DO UPDATE SET reason = excluded.reason
             WHERE excluded.reason = ? AND reference_tombstones.reason = ?",
        )
        .bind(reference.hash_fn as u8)
        .bind(reference.digest.clone())
        .bind(reason.to_db())
        .bind(TombstoneReason::DeletedForMe.to_db())
        .bind(TombstoneReason::DeletedForEveryone.to_db())
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    /// Tombstone the operation `op_hash`, which we processed in `topic`. The
    /// tombstone is stored against the operation's reference.
    pub(super) async fn add_tombstone(
        &self,
        topic: TopicId,
        op_hash: Hash,
        reason: TombstoneReason,
    ) -> anyhow::Result<()> {
        let Some(reference) = self
            .op_reference(topic, op_hash, HashFnId::ContentV1)
            .await?
        else {
            tracing::warn!(topic = ?topic.aliased(), "no reference to tombstone an operation by");
            return Ok(());
        };
        self.add_reference_tombstone(&reference, reason).await
    }
}
