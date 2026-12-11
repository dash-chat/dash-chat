use aliased::Aliasing;
use dashchat_utils::SeqNum;
use derive_more::derive::{Deref, From};
use p2panda::Hash;
use p2panda::operation::Header;
use p2panda::streams::ProcessedOperation;
use p2panda_auth::group::GroupAction;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::{
    AckedOp, ChatId, ChatPayload, DeviceGroupPayload, InboxPlaintext, Payload, StableChatId, Topic,
};
use crate::{
    AgentId, DeleteCandidate, DeviceId, HashFnId, OpReference, Profile, SystemNotification,
    TopicId, forward_edit_closure,
};

struct ContactRequestRecord {
    requested_at: i64,
    expires_at: i64,
    /// The topic the request asks to be answered on.
    reply_topic: Option<TopicId>,
}

/// The log on `inbox` in which `sender` writes to the inbox's owner before
/// their contact request is accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreacceptLog {
    pub inbox: Topic<crate::topic::kind::Inbox>,
    pub sender: DeviceId,
}

impl PreacceptLog {
    pub fn path(&self) -> String {
        crate::topic::preaccept_log_path(self.sender)
    }

    pub fn log_id(&self) -> crate::LogId {
        crate::topic::preaccept_log_id(self.inbox, self.sender).into()
    }
}

// TODO: rework this not as migrations, but as a single schema that, when changed,
//       triggers a re-projection of the db.
const MIGRATIONS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS devices (
        device_id BLOB PRIMARY KEY,
        agent_id BLOB NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS agents (
        agent_id BLOB PRIMARY KEY,
        blocked BOOLEAN NOT NULL DEFAULT FALSE
    )",
    "CREATE TABLE IF NOT EXISTS active_inboxes (
        topic_id BLOB NOT NULL PRIMARY KEY,
        expires_at_nanos INTEGER NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS group_chats (
        chat_id BLOB NOT NULL PRIMARY KEY
    )",
    "CREATE TABLE IF NOT EXISTS reference_tombstones (
        hash_fn INTEGER NOT NULL,
        digest BLOB NOT NULL,
        reason TEXT NOT NULL,
        PRIMARY KEY (hash_fn, digest)
    )",
    "CREATE TABLE IF NOT EXISTS chat_log_heads (
        topic_id BLOB NOT NULL,
        author_device_id BLOB NOT NULL,
        seq_num INTEGER NOT NULL,
        op_hash BLOB NOT NULL,
        PRIMARY KEY (topic_id, author_device_id)
    )",
    "CREATE TABLE IF NOT EXISTS device_profiles (
        device_id BLOB NOT NULL PRIMARY KEY,
        profile BLOB NOT NULL,
        timestamp INTEGER NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS contact_requests (
        peer_device_id BLOB NOT NULL,
        chat_id BLOB NOT NULL,
        requester_device_id BLOB NOT NULL,
        requested_at INTEGER,
        expires_at INTEGER,
        reply_topic_id BLOB,
        PRIMARY KEY (peer_device_id, requester_device_id)
    )",
    "CREATE TABLE IF NOT EXISTS accepted_direct_chats (
        peer_device_id BLOB PRIMARY KEY,
        space_id BLOB NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS direct_chats (
        stable_id BLOB NOT NULL PRIMARY KEY,
        peer_device_id BLOB NOT NULL UNIQUE
    )",
    "CREATE TABLE IF NOT EXISTS preaccept_logs (
        inbox_topic_id BLOB NOT NULL,
        sender_device_id BLOB NOT NULL,
        chat_id BLOB NOT NULL,
        PRIMARY KEY (inbox_topic_id, sender_device_id, chat_id)
    )",
    "CREATE TABLE IF NOT EXISTS message_acks (
        topic_id BLOB NOT NULL,
        acker_device_id BLOB NOT NULL,
        author_device_id BLOB NOT NULL,
        seq_num INTEGER NOT NULL,
        reference BLOB NOT NULL,
        PRIMARY KEY (topic_id, acker_device_id, author_device_id)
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

fn operation_timestamp(operation: &ProcessedOperation<Payload>) -> u64 {
    operation.processed().header().extensions.timestamp().into()
}

const MAX_LAMPORT: u64 = (1 << 53) - 1;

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
    fn to_db(self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .expect("TombstoneReason serializes to a string")
    }

    fn from_db(value: &str) -> anyhow::Result<Self> {
        Ok(serde_json::from_value(serde_json::Value::String(
            value.to_owned(),
        ))?)
    }
}

/// The [`OpProjection`] is a projection of the [`crate::stores::OpStore`] that is used to make streamlined queries.
/// It only contains data already present in the operations, just reshaped to be more queryable.
///
/// - Writes only occur in the [`Self::reduce`] method.
/// - The projection is populated by streaming operations through [`Self::reduce`].
/// - The projection can be purged and rebuilt by replaying operation streams.
/// - If a log is partially purged, the OpProjection can be deleted and the streams replayed from their new starting point.
/// - To achieve ACID compliance:
///   - every write must be idempotent in case operations need to be replayed.
///   - every write must be deterministic: e.g. a write cannot depend on [`crate::stores::LocalStore`] state.
#[derive(Clone)]
pub struct OpProjection {
    pool: SqlitePool,
}

impl OpProjection {
    pub async fn new(pool: SqlitePool) -> anyhow::Result<Self> {
        for sql in MIGRATIONS {
            sqlx::query(*sql).execute(&pool).await?;
        }

        let projection = Self { pool };
        Ok(projection)
    }

    pub async fn all_contact_agent_ids(&self) -> anyhow::Result<BTreeSet<AgentId>> {
        let rows: Vec<(AgentId,)> = sqlx::query_as("SELECT agent_id FROM agents")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }

    pub async fn lookup_contact_by_device_id(
        &self,
        device_id: DeviceId,
    ) -> anyhow::Result<Option<AgentId>> {
        let row: Option<(AgentId,)> =
            sqlx::query_as("SELECT agent_id FROM devices WHERE device_id = ?")
                .bind(device_id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|(id,)| id))
    }

    /// Look up the device ID for a given agent ID.
    ///
    /// This is temporary, and will not be needed once device gropus are
    /// implemented and [ChatMember] becomes [AgentId].
    pub async fn lookup_contact_by_agent_id(
        &self,
        agent_id: AgentId,
    ) -> anyhow::Result<Option<DeviceId>> {
        let row: Option<(DeviceId,)> =
            sqlx::query_as("SELECT device_id FROM devices WHERE agent_id = ?")
                .bind(agent_id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|(id,)| id))
    }

    /// Look up every device known to belong to a given agent.
    pub async fn lookup_devices_by_agent_id(
        &self,
        agent_id: AgentId,
    ) -> anyhow::Result<Vec<DeviceId>> {
        let rows: Vec<(DeviceId,)> =
            sqlx::query_as("SELECT device_id FROM devices WHERE agent_id = ?")
                .bind(agent_id)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }

    /// Look up multiple contacts in a single query.
    ///
    /// Returns a map from `DeviceId` to its `AgentId`. Devices that have no
    /// contact entry are simply absent from the map — the caller can compare
    /// against the input slice to find which lookups missed.
    pub async fn lookup_contacts(
        &self,
        device_ids: impl IntoIterator<Item = &DeviceId>,
    ) -> anyhow::Result<HashMap<DeviceId, AgentId>> {
        let device_ids = device_ids.into_iter().collect::<Vec<_>>();
        if device_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut q = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
            "SELECT device_id, agent_id FROM devices WHERE device_id IN (",
        );
        let mut ids = q.separated(", ");
        for id in device_ids {
            ids.push_bind(*id);
        }
        q.push(")");
        Ok(q.build_query_as::<(DeviceId, AgentId)>()
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .collect())
    }

    pub async fn is_author_blocked(&self, device_id: &DeviceId) -> anyhow::Result<bool> {
        let row: Option<(bool,)> = sqlx::query_as(
            "
            SELECT blocked FROM agents
            JOIN devices ON agents.agent_id = devices.agent_id
            WHERE devices.device_id = ?
            ",
        )
        .bind(device_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(blocked,)| blocked).unwrap_or(false))
    }

    pub async fn is_agent_blocked(&self, agent_id: AgentId) -> anyhow::Result<bool> {
        let row: Option<(bool,)> = sqlx::query_as("SELECT blocked FROM agents WHERE agent_id = ?")
            .bind(agent_id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|(blocked,)| blocked).unwrap_or(false))
    }

    /// The newest profile published by any device known to belong to the agent.
    pub async fn get_profile(&self, agent_id: AgentId) -> anyhow::Result<Option<Profile>> {
        let row: Option<(Profile,)> = sqlx::query_as(
            "
            SELECT profile FROM device_profiles
            JOIN devices ON device_profiles.device_id = devices.device_id
            WHERE devices.agent_id = ?
            ORDER BY timestamp DESC
            LIMIT 1
            ",
        )
        .bind(agent_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(profile,)| profile))
    }

    /// Whether either of us requested contact with the other.
    pub async fn has_contact_request_with(&self, peer: DeviceId) -> anyhow::Result<bool> {
        let row: Option<(i64,)> =
            sqlx::query_as("SELECT 1 FROM contact_requests WHERE peer_device_id = ?")
                .bind(peer)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.is_some())
    }

    /// Everyone a contact request between us is not accepted with yet.
    pub async fn unaccepted_request_peers(&self) -> anyhow::Result<Vec<DeviceId>> {
        let rows: Vec<(DeviceId,)> = sqlx::query_as(
            "SELECT DISTINCT peer_device_id FROM contact_requests
             WHERE peer_device_id NOT IN (SELECT peer_device_id FROM accepted_direct_chats)",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(peer,)| peer).collect())
    }

    /// Everyone a contact request between us was accepted with.
    pub async fn accepted_direct_chat_peers(&self) -> anyhow::Result<Vec<DeviceId>> {
        let rows: Vec<(DeviceId,)> =
            sqlx::query_as("SELECT peer_device_id FROM accepted_direct_chats")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(peer,)| peer).collect())
    }

    /// Every preaccept log between us and `peer`. Normally that is one log,
    /// written by whoever sent the contact request, or two when both of us
    /// requested the other.
    pub async fn preaccept_logs_with(&self, peer: DeviceId) -> anyhow::Result<Vec<PreacceptLog>> {
        let rows: Vec<(Topic<crate::topic::kind::Untyped>, DeviceId)> = sqlx::query_as(
            "SELECT DISTINCT l.inbox_topic_id, l.sender_device_id
             FROM preaccept_logs l
             JOIN contact_requests s ON s.chat_id = l.chat_id
             WHERE s.peer_device_id = ?",
        )
        .bind(peer)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(inbox, sender)| PreacceptLog {
                inbox: inbox.upcast(),
                sender,
            })
            .collect())
    }

    /// The peers we still hold preaccept logs with.
    pub async fn preaccept_peers(&self) -> anyhow::Result<Vec<DeviceId>> {
        let rows: Vec<(DeviceId,)> = sqlx::query_as(
            "SELECT DISTINCT s.peer_device_id
             FROM preaccept_logs l
             JOIN contact_requests s ON s.chat_id = l.chat_id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(peer,)| peer).collect())
    }

    /// Stop reading the preaccept logs between us and `peer`, because the
    /// space of our direct chat now holds everything in them. If an
    /// operation still arrives in one of the logs later, that log is read
    /// again.
    pub async fn forget_preaccept_logs(&self, peer: DeviceId) -> anyhow::Result<()> {
        sqlx::query(
            "DELETE FROM preaccept_logs WHERE chat_id IN
             (SELECT chat_id FROM contact_requests WHERE peer_device_id = ?)",
        )
        .bind(peer)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The space of our direct chat with `peer`, which exists once the
    /// contact request between us was accepted.
    pub async fn accepted_direct_chat(&self, peer: DeviceId) -> anyhow::Result<Option<ChatId>> {
        let row: Option<(Topic<crate::topic::kind::Untyped>,)> =
            sqlx::query_as("SELECT space_id FROM accepted_direct_chats WHERE peer_device_id = ?")
                .bind(peer)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|(space,)| ChatId::from_topic_id(TopicId::from(space))))
    }

    /// The id that the chat `chat` goes by now. For a direct chat that is its
    /// space once the contact request was accepted, also when `chat` is the
    /// id it went by before. Any other chat goes by `chat` itself.
    pub async fn current_chat_id(&self, chat: ChatId) -> anyhow::Result<ChatId> {
        let Some(peer) = self.direct_chat_peer(chat).await? else {
            return Ok(chat);
        };
        Ok(self.accepted_direct_chat(peer).await?.unwrap_or(chat))
    }

    /// The device our direct chat `chat` is with, if it is a direct chat.
    /// `chat` is either the space of an accepted chat or the id the chat
    /// went by from the start, which the frontend keeps knowing it by.
    pub async fn direct_chat_peer(&self, chat: ChatId) -> anyhow::Result<Option<DeviceId>> {
        let row: Option<(DeviceId,)> = sqlx::query_as(
            "SELECT peer_device_id FROM accepted_direct_chats WHERE space_id = ?1
             UNION SELECT peer_device_id FROM direct_chats WHERE stable_id = ?1",
        )
        .bind(chat.to_vec())
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(peer,)| peer))
    }

    /// The id the frontend knows the chat `chat` by. For a direct chat that
    /// is the one recorded when the chat was first heard of, whichever id
    /// `chat` is. Any other chat is known by `chat` itself.
    pub async fn stable_chat_id(&self, chat: ChatId) -> anyhow::Result<StableChatId> {
        let Some(peer) = self.direct_chat_peer(chat).await? else {
            return Ok(StableChatId::new(chat));
        };
        let row: Option<(Topic<crate::topic::kind::Untyped>,)> =
            sqlx::query_as("SELECT stable_id FROM direct_chats WHERE peer_device_id = ?")
                .bind(peer)
                .fetch_optional(&self.pool)
                .await?;
        let stable = row.map(|(stable,)| ChatId::from_topic_id(TopicId::from(stable)));
        Ok(StableChatId::new(stable.unwrap_or(chat)))
    }

    /// The space of every accepted direct chat, with the id the frontend
    /// knows that chat by.
    pub async fn stable_ids_of_spaces(&self) -> anyhow::Result<HashMap<TopicId, StableChatId>> {
        type Id = Topic<crate::topic::kind::Untyped>;
        let rows: Vec<(Id, Id)> = sqlx::query_as(
            "SELECT a.space_id, d.stable_id FROM accepted_direct_chats a
             JOIN direct_chats d ON d.peer_device_id = a.peer_device_id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(space, stable)| {
                let stable = ChatId::from_topic_id(TopicId::from(stable));
                (TopicId::from(space), StableChatId::new(stable))
            })
            .collect())
    }

    /// Record the id the frontend knows our direct chat with `peer` by,
    /// unless one is recorded already. It never changes afterwards.
    async fn record_direct_chat(&self, my_device: DeviceId, peer: DeviceId) -> anyhow::Result<()> {
        let stable = crate::pending_direct_chat_id(my_device, peer);
        sqlx::query("INSERT OR IGNORE INTO direct_chats (stable_id, peer_device_id) VALUES (?, ?)")
            .bind(stable.to_vec())
            .bind(peer)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Record a direct chat for every peer a database written before
    /// `direct_chats` existed has one with.
    pub async fn backfill_direct_chats(&self, my_device: DeviceId) -> anyhow::Result<()> {
        let peers: Vec<(DeviceId,)> = sqlx::query_as(
            "SELECT peer_device_id FROM contact_requests
             UNION SELECT peer_device_id FROM accepted_direct_chats",
        )
        .fetch_all(&self.pool)
        .await?;
        for (peer,) in peers {
            self.record_direct_chat(my_device, peer).await?;
        }
        Ok(())
    }

    pub async fn get_group_chat_ids(&self) -> anyhow::Result<Vec<ChatId>> {
        let rows: Vec<(Topic<crate::topic::kind::Untyped>,)> =
            sqlx::query_as("SELECT chat_id FROM group_chats")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .map(|(id,)| ChatId::from_topic_id(TopicId::from(id)))
            .collect())
    }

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
        .fetch_all(&self.pool)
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
        .fetch_all(&self.pool)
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
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(id,)| TopicId::from(id)).collect())
    }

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
        .fetch_optional(&self.pool)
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
        .fetch_all(&self.pool)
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
        .fetch_optional(&self.pool)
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
        .fetch_all(&self.pool)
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
        .fetch_all(&self.pool)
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
                .fetch_optional(&self.pool)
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
        .fetch_optional(&self.pool)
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
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.is_some())
    }

    pub async fn reduce(
        &self,
        me: AgentId,
        operation: &ProcessedOperation<Payload>,
        // XXX: once refined operation logs (e.g. `all_valid_ops`) are moved
        //      to the projection layer, this Node injection must be removed.
        node: BadUseOfNode,
    ) -> Result<Vec<SystemNotification>, ProjectionError> {
        let author = DeviceId::from(operation.author());
        // A preaccept operation is reduced as the chat operation it carries,
        // in the direct chat it was written for. It names that chat by a
        // placeholder id, which the chat no longer goes by once it has a space.
        let preaccept = node.preaccept_op(operation).await?;
        let preaccept_payload = preaccept
            .as_ref()
            .map(|op| Payload::Chat(op.payload.clone()));
        let payload = preaccept_payload.as_ref().unwrap_or(operation.message());
        self.enforce_blocklist(author, payload).await?;
        Self::enforce_lamport_bound(payload)?;
        let topic = match &preaccept {
            Some(op) => {
                self.claim_preaccept_chat(node.device_id(), operation.topic(), author, op)
                    .await?;
                self.current_chat_id(op.chat_id).await?.into()
            }
            None => operation.topic(),
        };

        let plaintext = match &preaccept {
            Some(op) => Some(op.plaintext.clone()),
            None => node
                .op_store
                .plaintext(operation.processed().operation.clone())
                .await?
                .map(|body| body.to_bytes()),
        };
        let mut events = Vec::new();
        if let Some(plaintext) = plaintext {
            self.record_op_reference(topic, operation, &plaintext, preaccept.is_some())
                .await?;
            events.extend(self.tombstone_notice(topic, operation.id()).await?);
        }

        let event = match &payload {
            Payload::Chat(ChatPayload::MessageAck { acks }) => {
                let mut delivered = BTreeMap::new();
                for (acked_author, acked) in acks {
                    self.record_message_ack(topic, author, *acked_author, acked)
                        .await?;
                    // Announced even when the store already held it; only an ack
                    // behind the recorded one is skipped.
                    let current = self
                        .recorded_message_ack(topic, author, *acked_author)
                        .await?
                        == Some(acked.seq);
                    if current && self.ack_counts_as_delivered(author, *acked_author).await? {
                        delivered.insert(*acked_author, acked.clone());
                    }
                }
                (!delivered.is_empty()).then_some(SystemNotification::MessageAcks {
                    topic,
                    acks: delivered,
                })
            }

            // Only group chat creation publishes this (`Node::create_chat_group`),
            // so it is what defines a topic as a group chat in the projection.
            Payload::Chat(ChatPayload::IntroduceAgents { agents }) => {
                let chat_id = ChatId::from_topic_id(topic);
                self.mark_group_as_group_chat(chat_id).await?;
                // Announced even when the group was already marked: the iOS push
                // extension marks it in the shared store first, and the app's
                // frontend still has to hear about it.
                events.push(SystemNotification::GroupChatAdded { chat_id });
                for (device_id, agent_id) in agents {
                    self.save_agent_mapping(*device_id, *agent_id).await?;
                }
                Some(SystemNotification::AgentsIntroduced {
                    agents: agents.clone(),
                })
            }

            Payload::Chat(ChatPayload::DeleteMessage { targets }) => {
                let (canonical, copies) = self.resolve_delete_targets(topic, targets).await?;
                let header = operation.processed().header();
                if self
                    .validate_delete(topic, &header, &canonical, node)
                    .await?
                {
                    for target in targets {
                        self.add_reference_tombstone(target, TombstoneReason::DeletedForEveryone)
                            .await?;
                    }
                    Some(SystemNotification::Tombstones {
                        topic: topic.into(),
                        hashes: copies,
                        reason: TombstoneReason::DeletedForEveryone,
                    })
                } else {
                    None
                }
            }

            Payload::Chat(ChatPayload::EditMessage { target, .. }) => {
                // An edit of an already-tombstoned message is itself tombstoned,
                // inheriting the referent's reason. This is how a delete-for-me
                // (which only names the original message) reaches edits that
                // arrive after the delete, and it keeps a delete-for-everyone's
                // late edits from lingering too. Edits of live messages are
                // validated later in `process_app`.
                if let Some((edit_hash, reason)) = self.tombstoned_copy(topic, target).await? {
                    let self_hash = operation.processed().header().hash();
                    self.add_tombstone(topic.into(), self_hash, reason).await?;
                    Some(SystemNotification::Tombstones {
                        topic: topic.into(),
                        hashes: BTreeSet::from_iter([edit_hash]),
                        reason,
                    })
                } else {
                    None
                }
            }

            Payload::Chat(ChatPayload::SetProfile(profile)) => {
                self.reduce_profile(author, profile, operation).await?
            }

            Payload::DeviceGroup(p) => {
                // Only my own devices write to my device group, and the device
                // group space's membership is the authority on which devices are
                // mine. An op on any other topic (e.g. a chat space, whose
                // members are not my devices) or from a non-member must never
                // affect my state, above all not map its author onto my agent.
                let device_group_topic: TopicId = node.device_group_topic().into();
                if topic != device_group_topic {
                    return Err(ProjectionError::invalid(format!(
                        "device group payload on non-device-group topic {:?}",
                        topic.aliased()
                    )));
                }
                let is_member = node
                    .space_members(topic)
                    .await?
                    .iter()
                    .any(|(member, _)| *member == author);
                if !is_member {
                    return Err(ProjectionError::invalid(format!(
                        "device group op authored by non-member {:?}",
                        author.aliased()
                    )));
                }
                match p {
                    DeviceGroupPayload::SetProfile(profile) => {
                        self.save_agent_mapping(author, me).await?;
                        self.reduce_profile(author, profile, operation).await?
                    }
                    DeviceGroupPayload::AddContact {
                        agent_id,
                        direct_chat_topic_id,
                        device_pubkey,
                    } => {
                        self.ensure_agent(*agent_id).await?;
                        self.register_contact_direct_chat(
                            node.device_id(),
                            *agent_id,
                            *device_pubkey,
                            *direct_chat_topic_id,
                        )
                        .await?;
                        None
                    }
                    DeviceGroupPayload::PendingContactRequest(request) => {
                        self.register_contact_request(
                            node.device_id(),
                            author,
                            request.device_pubkey,
                        )
                        .await?;
                        None
                    }
                    DeviceGroupPayload::BlockAgent(agent_id) => {
                        self.block_agent(*agent_id).await?;
                        None
                    }
                    DeviceGroupPayload::UnblockAgent(agent_id) => {
                        self.unblock_agent(*agent_id).await?;
                        None
                    }
                    DeviceGroupPayload::DeleteForMe(delete) => {
                        // It may name the id the chat went by before its
                        // request was accepted.
                        let chat_id = self.current_chat_id(delete.chat_id).await?;
                        let hashes = self
                            .tombstone_message_for_me(chat_id, &delete.message, node)
                            .await?;
                        Some(SystemNotification::Tombstones {
                            topic: chat_id.into(),
                            hashes,
                            reason: TombstoneReason::DeletedForMe,
                        })
                    }
                    _ => None,
                }
            }

            // ACID: TODO: it's not correct to unconditionally save contact info here.
            //             This needs to be limited to only accepted requests.
            Payload::Inbox(sealed) => match node.0.open_sealed_payload(topic, author, sealed) {
                Ok(InboxPlaintext::ContactRequest {
                    agent_id,
                    profile,
                    expires_at,
                    reply_topic,
                    ..
                }) => {
                    Self::enforce_contact_requests_log(operation)?;
                    let me = node.device_id();
                    let peer = node.0.sealed_peer(topic, author, sealed)?;
                    let recipient = if author == me { peer } else { me };
                    self.register_contact_request(me, author, recipient).await?;
                    let requested_at = operation_timestamp(operation);
                    self.record_contact_request(
                        peer,
                        author,
                        requested_at,
                        expires_at,
                        reply_topic.into(),
                    )
                    .await?;
                    Some(
                        self.introduce_agent(author, agent_id, &profile, operation)
                            .await?,
                    )
                }
                Ok(InboxPlaintext::ContactRequestAccept {
                    agent_id,
                    profile,
                    direct_chat_id,
                    ..
                }) => {
                    Self::enforce_contact_requests_log(operation)?;
                    let me = node.device_id();
                    let peer = node.0.sealed_peer(topic, author, sealed)?;
                    let requester = if author == me { peer } else { me };
                    if self
                        .request_is_answered_on(me, peer, requester, topic)
                        .await?
                        && self.can_be_direct_chat_with(peer, direct_chat_id).await?
                    {
                        events.push(self.accept_direct_chat(me, peer, direct_chat_id).await?);
                    } else {
                        tracing::warn!(
                            op = ?operation.id().aliased(),
                            peer = ?peer.aliased(),
                            "ignoring an acceptance: it answers no standing request, or names a chat in use"
                        );
                    }
                    Some(
                        self.introduce_agent(author, agent_id, &profile, operation)
                            .await?,
                    )
                }
                // One that reaches here sits outside its preaccept log.
                Ok(InboxPlaintext::Preaccept { .. }) | Err(_) => None,
            },

            _ => {
                // Nothing to do.
                None
            }
        };

        if let Payload::Chat(chat_payload) = &payload {
            if let ChatPayload::Message(message) = chat_payload {
                self.record_chat_lamport(topic, message.lamport).await?;
            }
            // An ack names a position in the chat's own log, which a
            // preaccept operation only takes once it is republished there.
            if !matches!(chat_payload, ChatPayload::MessageAck { .. }) && preaccept.is_none() {
                let header = &operation.processed().header();
                self.record_chat_log_head(topic, author, header.seq_num, header.hash())
                    .await?;
            }
        }

        events.extend(event);
        Ok(events)
    }

    // === helpers === //

    /// Record a profile `author` published, notifying when it is newer than
    /// the one held for that device.
    async fn reduce_profile(
        &self,
        author: DeviceId,
        profile: &Profile,
        operation: &ProcessedOperation<Payload>,
    ) -> anyhow::Result<Option<SystemNotification>> {
        let changed = self
            .save_profile(author, profile.clone(), operation_timestamp(operation))
            .await?;
        if !changed {
            return Ok(None);
        }
        Ok(Some(SystemNotification::ProfileChanged {
            device_id: author,
            agent_id: self.lookup_contact_by_device_id(author).await?,
        }))
    }

    /// While the contact is blocked, invalidate all operations from them except for the necessary ones.
    async fn enforce_blocklist(
        &self,
        author: DeviceId,
        payload: &Payload,
    ) -> Result<(), ProjectionError> {
        if self.is_author_blocked(&author).await? {
            let allow = match payload {
                // Group info messages are necessary to maintain group chats.
                Payload::Chat(ChatPayload::GroupInfo(_)) => true,
                // All other operations are invalid.
                _ => false,
            };
            if !allow {
                return Err(ProjectionError::invalid(format!(
                    "author {author} is blocked"
                )));
            }
        };
        Ok(())
    }

    fn enforce_lamport_bound(payload: &Payload) -> Result<(), ProjectionError> {
        if let Payload::Chat(ChatPayload::Message(message)) = payload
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
    async fn resolve_delete_targets(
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
    async fn tombstoned_copy(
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
    async fn validate_delete(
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

    // === setters === //

    /// Record the log a preaccept operation sits in, and the pending chat
    /// between its two parties like their contact request does. The two
    /// travel in different logs and either can be reduced first.
    async fn claim_preaccept_chat(
        &self,
        my_device: DeviceId,
        inbox: TopicId,
        author: DeviceId,
        op: &crate::node::PreacceptOp,
    ) -> Result<(), ProjectionError> {
        let recipient = if author == my_device {
            op.peer
        } else {
            my_device
        };
        self.register_contact_request(my_device, author, recipient)
            .await?;
        sqlx::query(
            "INSERT OR IGNORE INTO preaccept_logs (inbox_topic_id, sender_device_id, chat_id) VALUES (?, ?, ?)",
        )
        .bind(inbox.as_bytes().to_vec())
        .bind(author)
        .bind(op.chat_id.to_vec())
        .execute(&self.pool)
        .await
        .map_err(anyhow::Error::from)?;
        Ok(())
    }

    /// The contact request between us and `peer` is accepted, and `space` is
    /// the space of our direct chat from now on.
    ///
    /// Reducing a `ContactRequestAccept` that answers a request leads here,
    /// on both sides: whoever accepted reduces their own. Two requests that
    /// cross do not lead here until one of them is answered that way.
    async fn accept_direct_chat(
        &self,
        my_device: DeviceId,
        peer: DeviceId,
        space: ChatId,
    ) -> anyhow::Result<SystemNotification> {
        let chat_id = self
            .record_accepted_direct_chat(my_device, peer, space)
            .await?;
        Ok(SystemNotification::DirectChatAccepted { peer, chat_id })
    }

    /// Record `space` as the space of our direct chat with `peer`, unless one
    /// is recorded already, and return the recorded one.
    ///
    /// What was recorded under the id the chat went by while pending moves to
    /// the space, which the chat goes by from now on. Operations written before
    /// and after the acceptance refer to each other, and they only find each
    /// other under one id.
    async fn record_accepted_direct_chat(
        &self,
        my_device: DeviceId,
        peer: DeviceId,
        space: ChatId,
    ) -> anyhow::Result<ChatId> {
        self.record_direct_chat(my_device, peer).await?;
        sqlx::query(
            "INSERT OR IGNORE INTO accepted_direct_chats (peer_device_id, space_id) VALUES (?, ?)",
        )
        .bind(peer)
        .bind(space.to_vec())
        .execute(&self.pool)
        .await?;
        let space = self.accepted_direct_chat(peer).await?.unwrap_or(space);
        if let Some(pending) = self.pending_direct_chat(peer).await? {
            sqlx::query("UPDATE OR IGNORE op_references SET topic_id = ? WHERE topic_id = ?")
                .bind(space.to_vec())
                .bind(pending.to_vec())
                .execute(&self.pool)
                .await?;
            let lamport = self.max_chat_lamport(pending.into()).await?;
            self.record_chat_lamport(space.into(), lamport).await?;
        }
        Ok(space)
    }

    /// The id our direct chat with `peer` went by while its contact request
    /// was pending, if either of us requested the other.
    async fn pending_direct_chat(&self, peer: DeviceId) -> anyhow::Result<Option<ChatId>> {
        let row: Option<(Topic<crate::topic::kind::Untyped>,)> =
            sqlx::query_as("SELECT chat_id FROM contact_requests WHERE peer_device_id = ?")
                .bind(peer)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|(chat,)| ChatId::from_topic_id(TopicId::from(chat))))
    }

    /// When the contact request `requester` sent in our direct chat with
    /// `peer` was written, and until when it stands.
    async fn contact_request(
        &self,
        peer: DeviceId,
        requester: DeviceId,
    ) -> anyhow::Result<Option<ContactRequestRecord>> {
        type Row = (i64, i64, Option<Topic<crate::topic::kind::Untyped>>);
        let row: Option<Row> = sqlx::query_as(
            "SELECT requested_at, expires_at, reply_topic_id FROM contact_requests WHERE peer_device_id = ? AND requester_device_id = ? AND requested_at IS NOT NULL",
        )
        .bind(peer)
        .bind(requester)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(
            |(requested_at, expires_at, reply_topic)| ContactRequestRecord {
                requested_at,
                expires_at,
                reply_topic: reply_topic.map(TopicId::from),
            },
        ))
    }

    async fn record_contact_request(
        &self,
        peer: DeviceId,
        requester: DeviceId,
        requested_at: u64,
        expires_at: u64,
        reply_topic: TopicId,
    ) -> anyhow::Result<()> {
        let requested_at = i64::try_from(requested_at).unwrap_or(i64::MAX);
        sqlx::query(
            "UPDATE contact_requests SET requested_at = ?, expires_at = ?, reply_topic_id = ? WHERE peer_device_id = ? AND requester_device_id = ? AND (requested_at IS NULL OR requested_at < ?)",
        )
        .bind(requested_at)
        .bind(i64::try_from(expires_at).unwrap_or(i64::MAX))
        .bind(reply_topic.as_bytes().to_vec())
        .bind(peer)
        .bind(requester)
        .bind(requested_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Whether two requests crossed: each of us requested the other before
    /// the other's request expired. That accepts nothing yet. One of us two
    /// then answers the other's request with a `ContactRequestAccept`
    /// without being asked, which creates the space and accepts the chat.
    pub async fn requests_crossed(
        &self,
        my_device: DeviceId,
        peer: DeviceId,
    ) -> anyhow::Result<bool> {
        let (Some(mine), Some(theirs)) = (
            self.contact_request(peer, my_device).await?,
            self.contact_request(peer, peer).await?,
        ) else {
            return Ok(false);
        };
        Ok(mine.requested_at <= theirs.expires_at && theirs.requested_at <= mine.expires_at)
    }

    /// Whether an acceptance on `topic` answers the request `requester` sent:
    /// the request may still be accepted, and asked to be answered there.
    async fn request_is_answered_on(
        &self,
        my_device: DeviceId,
        peer: DeviceId,
        requester: DeviceId,
        topic: TopicId,
    ) -> anyhow::Result<bool> {
        let request = self.acceptable_request(my_device, peer, requester).await?;
        Ok(request.is_some_and(|request| request.reply_topic == Some(topic)))
    }

    /// The request `requester` sent, when the other of us two may still
    /// accept it. They may not once they wrote a request of their own after
    /// it expired, which has replaced it.
    async fn acceptable_request(
        &self,
        my_device: DeviceId,
        peer: DeviceId,
        requester: DeviceId,
    ) -> anyhow::Result<Option<ContactRequestRecord>> {
        let Some(request) = self.contact_request(peer, requester).await? else {
            return Ok(None);
        };
        let acceptor = if requester == my_device {
            peer
        } else {
            my_device
        };
        let replaced = self
            .contact_request(peer, acceptor)
            .await?
            .is_some_and(|later| later.requested_at > request.expires_at);
        Ok((!replaced).then_some(request))
    }

    /// A contact request and its acceptance only count in the log of an
    /// inbox topic they are published in, never as a message of some chat.
    fn enforce_contact_requests_log(
        operation: &ProcessedOperation<Payload>,
    ) -> Result<(), ProjectionError> {
        let log_id = operation.processed().header().extensions.log_id();
        if log_id != crate::topic::contact_requests_log_id(operation.topic()) {
            return Err(ProjectionError::invalid(
                "contact request outside the contact requests log",
            ));
        }
        Ok(())
    }

    /// Whether we may still accept the contact request `peer` sent us.
    pub async fn can_accept_request(
        &self,
        my_device: DeviceId,
        peer: DeviceId,
    ) -> anyhow::Result<bool> {
        let request = self.acceptable_request(my_device, peer, peer).await?;
        Ok(request.is_some())
    }

    /// Record a contact request between its requester and recipient, when we
    /// are one of the two, with the id our direct chat goes by until the
    /// request is accepted.
    async fn register_contact_request(
        &self,
        my_device: DeviceId,
        requester: DeviceId,
        recipient: DeviceId,
    ) -> anyhow::Result<()> {
        let peer = if requester == my_device {
            recipient
        } else if recipient == my_device {
            requester
        } else {
            return Ok(());
        };
        self.record_direct_chat(my_device, peer).await?;
        let chat = crate::pending_direct_chat_id(my_device, peer);
        sqlx::query(
            "INSERT OR IGNORE INTO contact_requests (peer_device_id, chat_id, requester_device_id) VALUES (?, ?, ?)",
        )
        .bind(peer)
        .bind(chat.to_vec())
        .bind(requester)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Whether `chat` is free to be our direct chat with `peer`: it is not a
    /// group chat, and not a direct chat with someone else.
    pub async fn can_be_direct_chat_with(
        &self,
        peer: DeviceId,
        chat: ChatId,
    ) -> anyhow::Result<bool> {
        let claimed = self
            .direct_chat_peer(chat)
            .await?
            .is_some_and(|known_peer| known_peer != peer);
        Ok(!claimed && !self.is_group_chat(chat).await?)
    }

    /// Record the space of a contact's direct chat from our own contact
    /// marker, which is published once the contact request was accepted.
    async fn register_contact_direct_chat(
        &self,
        my_device: DeviceId,
        agent_id: AgentId,
        device: Option<DeviceId>,
        space: ChatId,
    ) -> anyhow::Result<()> {
        let peers = match device {
            Some(device) => vec![device],
            None => self.lookup_devices_by_agent_id(agent_id).await?,
        };
        if peers.is_empty() {
            // Only a marker from before it named the contact's device gets here.
            tracing::warn!(
                agent = ?agent_id.aliased(),
                "a contact marker names no device, and none is known for its agent: no direct chat recorded"
            );
        }
        for peer in peers {
            if !self.can_be_direct_chat_with(peer, space).await? {
                continue;
            }
            self.record_accepted_direct_chat(my_device, peer, space)
                .await?;
        }
        Ok(())
    }

    async fn introduce_agent(
        &self,
        device_id: DeviceId,
        agent_id: AgentId,
        profile: &Profile,
        operation: &ProcessedOperation<Payload>,
    ) -> anyhow::Result<SystemNotification> {
        self.save_agent_mapping(device_id, agent_id).await?;
        self.save_profile(device_id, profile.clone(), operation_timestamp(operation))
            .await?;
        Ok(SystemNotification::AgentsIntroduced {
            agents: BTreeMap::from([(device_id, agent_id)]),
        })
    }

    async fn save_agent_mapping(
        &self,
        device_id: DeviceId,
        agent_id: AgentId,
    ) -> anyhow::Result<()> {
        sqlx::query("INSERT OR IGNORE INTO devices (device_id, agent_id) VALUES (?, ?)")
            .bind(device_id)
            .bind(agent_id)
            .execute(&self.pool)
            .await?;

        sqlx::query("INSERT OR IGNORE INTO agents (agent_id) VALUES (?)")
            .bind(agent_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn ensure_agent(&self, agent_id: AgentId) -> anyhow::Result<()> {
        sqlx::query("INSERT OR IGNORE INTO agents (agent_id) VALUES (?)")
            .bind(agent_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Keep the newest profile per device. The same profile reaches us once
    /// per chat it was published to, and an older one may arrive after a newer
    /// one, so a write only lands when `timestamp` is newer than the row's.
    /// Returns whether the held profile differs from before.
    async fn save_profile(
        &self,
        device_id: DeviceId,
        profile: Profile,
        timestamp: u64,
    ) -> anyhow::Result<bool> {
        let current: Option<(Profile, i64)> =
            sqlx::query_as("SELECT profile, timestamp FROM device_profiles WHERE device_id = ?")
                .bind(device_id)
                .fetch_optional(&self.pool)
                .await?;
        let timestamp = i64::try_from(timestamp)?;
        if let Some((_, held)) = current
            && held >= timestamp
        {
            return Ok(false);
        }
        let changed = current.is_none_or(|(held, _)| held != profile);
        sqlx::query(
            "
            INSERT INTO device_profiles (device_id, profile, timestamp) VALUES (?, ?, ?)
            ON CONFLICT(device_id) DO UPDATE SET
                profile = excluded.profile,
                timestamp = excluded.timestamp
            ",
        )
        .bind(device_id)
        .bind(profile)
        .bind(timestamp)
        .execute(&self.pool)
        .await?;
        Ok(changed)
    }

    async fn block_agent(&self, agent_id: AgentId) -> anyhow::Result<()> {
        sqlx::query("UPDATE agents SET blocked = TRUE WHERE agent_id = ?")
            .bind(agent_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn unblock_agent(&self, agent_id: AgentId) -> anyhow::Result<()> {
        sqlx::query("UPDATE agents SET blocked = FALSE WHERE agent_id = ?")
            .bind(agent_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn mark_group_as_group_chat(&self, chat_id: ChatId) -> anyhow::Result<()> {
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
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.is_some())
    }

    /// Tombstone every operation `message` names and their entire current
    /// edit chains in `chat_id` with [`TombstoneReason::DeletedForMe`],
    /// returning the hashes tombstoned so callers can notify the frontend of
    /// all of them (not just the named ones).
    async fn tombstone_message_for_me(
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

    async fn record_op_reference(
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
    async fn add_op_reference(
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
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The notification that tells the frontend an operation was already
    /// tombstoned when we processed it, if it was. This happens for a copy of
    /// a message that was deleted earlier, such as one deleted from a
    /// preaccept log whose author then publishes it again into the space.
    async fn tombstone_notice(
        &self,
        topic: TopicId,
        op_hash: Hash,
    ) -> anyhow::Result<Option<SystemNotification>> {
        let reason = self.tombstone_reason(topic, op_hash).await?;
        Ok(reason.map(|reason| SystemNotification::Tombstones {
            topic: topic.into(),
            hashes: BTreeSet::from_iter([op_hash]),
            reason,
        }))
    }

    /// Record the latest processed non-ack chat operation per (topic, author).
    /// Monotonic upsert: an existing row is only replaced by a higher seq_num,
    /// so replays are idempotent.
    async fn record_chat_log_head(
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
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Record a processed message's lamport counter into the per-topic
    /// maximum. Monotonic upsert like [`Self::record_chat_log_head`], so
    /// replays are idempotent.
    async fn record_chat_lamport(&self, topic: TopicId, lamport: u64) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO chat_lamports (topic_id, lamport)
             VALUES (?, ?)
             ON CONFLICT (topic_id) DO UPDATE SET
                 lamport = excluded.lamport
             WHERE excluded.lamport > chat_lamports.lamport",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(i64::try_from(lamport)?)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The highest message lamport processed in this topic, or 0 when none
    /// carried one (see `ChatMessageContent::lamport`).
    pub async fn max_chat_lamport(&self, topic: TopicId) -> anyhow::Result<u64> {
        let lamport: Option<i64> =
            sqlx::query_scalar("SELECT lamport FROM chat_lamports WHERE topic_id = ?")
                .bind(topic.as_bytes().to_vec())
                .fetch_optional(&self.pool)
                .await?;
        Ok(lamport.map(u64::try_from).transpose()?.unwrap_or(0))
    }

    /// Whether an ack by `acker` counts toward "delivered" for ops authored by
    /// `author`: the two devices must not belong to the same agent, with
    /// unknown mappings counting as different — mirroring
    /// [`Self::delivered_acks`].
    async fn ack_counts_as_delivered(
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
    async fn record_message_ack(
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
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The seq `acker` has acknowledged of `author`'s log, if any.
    async fn recorded_message_ack(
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
        .fetch_optional(&self.pool)
        .await?;
        Ok(seq.map(|seq| SeqNum::try_from(seq)).transpose()?)
    }

    /// Tombstone every copy of the operation that `reference` names,
    /// including copies we have not processed yet.
    ///
    /// Reasons are first-write-wins, with one deliberate
    /// exception: a `DeletedForMe` upgrades an existing `DeletedForEveryone` (so
    /// a message I deleted for myself vanishes even when it's also deleted for
    /// everyone). Every other combination keeps the existing reason.
    async fn add_reference_tombstone(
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
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Tombstone the operation `op_hash`, which we processed in `topic`. The
    /// tombstone is stored against the operation's reference.
    async fn add_tombstone(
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

fn hash_from_db(bytes: Vec<u8>) -> anyhow::Result<Hash> {
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("op_hash is not 32 bytes"))?;
    Ok(Hash::from_bytes(arr))
}

#[derive(Debug)]
pub enum ProjectionError {
    InvalidOp(String),
    Any(anyhow::Error),
}

impl ProjectionError {
    pub fn invalid(msg: impl Into<String>) -> Self {
        Self::InvalidOp(msg.into())
    }
}

impl From<anyhow::Error> for ProjectionError {
    fn from(error: anyhow::Error) -> Self {
        Self::Any(error)
    }
}

#[derive(Clone, Deref, From)]
#[deprecated = "XXX: this is temporary only until we properly implement projections of operations. Until then we grab data directly from the node."]
pub struct BadUseOfNode(crate::Node);

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::{stores::create_sqlite_pool, topic::kind};

    fn agent(n: u8) -> AgentId {
        AgentId::from(crate::ActorId::from(
            p2panda::SigningKey::from_bytes(&[n; 32]).verifying_key(),
        ))
    }

    fn device(n: u8) -> DeviceId {
        DeviceId::from(p2panda::SigningKey::from_bytes(&[n; 32]).verifying_key())
    }

    fn hash_reference(hash: Hash) -> OpReference {
        OpReference {
            hash_fn: HashFnId::ContentV1,
            digest: hash.as_bytes().to_vec(),
        }
    }

    async fn record_reference(
        db: &OpProjection,
        topic: TopicId,
        hash: Hash,
        seq: SeqNum,
    ) -> OpReference {
        let reference = hash_reference(hash);
        sqlx::query(
            "INSERT INTO op_references (topic_id, op_hash, hash_fn, digest, seq_num)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(hash.as_bytes().to_vec())
        .bind(reference.hash_fn as u8)
        .bind(reference.digest.clone())
        .bind(seq as i64)
        .execute(&db.pool)
        .await
        .unwrap();
        reference
    }

    async fn projection() -> OpProjection {
        let dir = tempfile::tempdir().unwrap();
        let pool = create_sqlite_pool(
            dir.path().join("op_projection.db"),
            &sqlite_gate::SqliteGate::default(),
        )
        .await
        .unwrap()
        .pool()
        .clone();
        // Keep the tempdir alive for the duration of the pool by leaking it; the
        // OS reclaims it when the test process exits.
        std::mem::forget(dir);
        OpProjection::new(pool).await.unwrap()
    }

    fn profile(name: &str) -> Profile {
        Profile {
            name: name.to_string(),
            surname: None,
            avatar: None,
            about: None,
        }
    }

    #[tokio::test]
    async fn test_contact_marker_records_a_direct_chat_no_request_named() {
        let db = projection().await;
        let (peer, chat) = (device(10), ChatId::from_topic_id([7; 32].into()));
        db.save_agent_mapping(peer, agent(1)).await.unwrap();

        db.register_contact_direct_chat(device(1), agent(1), None, chat)
            .await
            .unwrap();

        assert_eq!(db.direct_chat_peer(chat).await.unwrap(), Some(peer));
    }

    /// A rebuild may replay our contact marker before anything that tells
    /// whose device the contact's is, or without it. The marker names the
    /// device, so the chat is known by its stable id from the first mention.
    #[tokio::test]
    async fn test_contact_marker_alone_gives_the_chat_its_stable_id() {
        let db = projection().await;
        let (me, peer) = (device(1), device(10));
        let space = ChatId::from_topic_id([7; 32].into());

        db.register_contact_direct_chat(me, agent(1), Some(peer), space)
            .await
            .unwrap();

        let stable = db.stable_chat_id(space).await.unwrap();
        assert_eq!(stable.named(), crate::pending_direct_chat_id(me, peer));
        assert_eq!(db.current_chat_id(stable.named()).await.unwrap(), space);

        db.register_contact_request(me, peer, me).await.unwrap();
        db.accept_direct_chat(me, peer, space).await.unwrap();
        assert_eq!(db.stable_chat_id(space).await.unwrap(), stable);
    }

    #[tokio::test]
    async fn test_stable_chat_id_outlives_the_acceptance() {
        let db = projection().await;
        let (me, peer) = (device(1), device(10));
        let space = ChatId::from_topic_id([7; 32].into());
        let group = ChatId::from_topic_id([8; 32].into());

        db.register_contact_request(me, me, peer).await.unwrap();
        let pending = crate::pending_direct_chat_id(me, peer);
        let stable = db.stable_chat_id(pending).await.unwrap();
        assert_eq!(db.current_chat_id(stable.named()).await.unwrap(), pending);

        db.accept_direct_chat(me, peer, space).await.unwrap();

        assert_eq!(db.stable_chat_id(pending).await.unwrap(), stable);
        assert_eq!(db.stable_chat_id(space).await.unwrap(), stable);
        assert_eq!(db.current_chat_id(stable.named()).await.unwrap(), space);
        assert_eq!(db.stable_chat_id(group).await.unwrap().named(), group);
        assert_eq!(
            db.stable_ids_of_spaces().await.unwrap(),
            HashMap::from([(space.into(), stable)])
        );
    }

    #[tokio::test]
    async fn test_backfill_records_direct_chats_written_before_the_table() {
        let db = projection().await;
        let (me, peer) = (device(1), device(10));
        let space = ChatId::from_topic_id([7; 32].into());
        db.accept_direct_chat(me, peer, space).await.unwrap();
        let stable = db.stable_chat_id(space).await.unwrap();
        sqlx::query("DELETE FROM direct_chats")
            .execute(&db.pool)
            .await
            .unwrap();
        assert_eq!(db.stable_chat_id(space).await.unwrap().named(), space);

        db.backfill_direct_chats(me).await.unwrap();
        db.backfill_direct_chats(me).await.unwrap();

        assert_eq!(db.stable_chat_id(space).await.unwrap(), stable);
    }

    /// A profile only lands when newer than the device's, and an agent's
    /// profile is the newest across its devices.
    #[tokio::test]
    async fn test_newest_profile_wins() {
        let db = projection().await;
        let agent_a = agent(1);
        let (d1, d2) = (device(10), device(11));
        db.save_agent_mapping(d1, agent_a).await.unwrap();
        db.save_agent_mapping(d2, agent_a).await.unwrap();

        assert!(db.save_profile(d1, profile("second"), 20).await.unwrap());
        assert!(!db.save_profile(d1, profile("first"), 10).await.unwrap());
        assert!(!db.save_profile(d1, profile("second"), 21).await.unwrap());
        assert_eq!(
            db.get_profile(agent_a).await.unwrap(),
            Some(profile("second"))
        );

        assert!(db.save_profile(d2, profile("third"), 30).await.unwrap());
        assert_eq!(
            db.get_profile(agent_a).await.unwrap(),
            Some(profile("third"))
        );

        assert!(
            db.save_profile(device(99), profile("stranger"), 40)
                .await
                .unwrap()
        );
        assert_eq!(db.get_profile(agent(2)).await.unwrap(), None);
    }

    /// Blocking an agent blocks every device that maps to it, and unblocking
    /// restores every device.
    #[tokio::test]
    async fn test_block_applies_to_all_devices_of_agent() {
        let db = projection().await;

        let agent_a = agent(1);
        let agent_b = agent(2);
        let (d1, d2, d3) = (device(10), device(11), device(20));

        // agent_a controls two devices, agent_b controls one.
        db.save_agent_mapping(d1, agent_a).await.unwrap();
        db.save_agent_mapping(d2, agent_a).await.unwrap();
        db.save_agent_mapping(d3, agent_b).await.unwrap();

        // Nothing blocked initially.
        assert!(!db.is_author_blocked(&d1).await.unwrap());
        assert!(!db.is_author_blocked(&d2).await.unwrap());
        assert!(!db.is_author_blocked(&d3).await.unwrap());

        db.block_agent(agent_a).await.unwrap();

        // Both of agent_a's devices are blocked; agent_b's device is not.
        assert!(db.is_author_blocked(&d1).await.unwrap());
        assert!(db.is_author_blocked(&d2).await.unwrap());
        assert!(!db.is_author_blocked(&d3).await.unwrap());

        db.unblock_agent(agent_a).await.unwrap();

        // Unblocking restores every device of the agent.
        assert!(!db.is_author_blocked(&d1).await.unwrap());
        assert!(!db.is_author_blocked(&d2).await.unwrap());
        assert!(!db.is_author_blocked(&d3).await.unwrap());
    }

    /// A device with no contact entry is never considered blocked.
    #[tokio::test]
    async fn test_unknown_device_is_not_blocked() {
        let db = projection().await;
        assert!(!db.is_author_blocked(&device(99)).await.unwrap());
    }

    /// A device newly mapped to an already-blocked agent is immediately blocked,
    /// since the block lives on the agent, not the device.
    #[tokio::test]
    async fn test_block_covers_devices_added_after_block() {
        let db = projection().await;
        let agent_a = agent(1);

        db.save_agent_mapping(device(10), agent_a).await.unwrap();
        db.block_agent(agent_a).await.unwrap();

        // A second device shows up for the same agent after the block.
        db.save_agent_mapping(device(11), agent_a).await.unwrap();

        assert!(db.is_author_blocked(&device(11)).await.unwrap());
    }

    /// `all_contact_agent_ids` returns one entry per agent, even when an agent
    /// has multiple devices, and includes blocked agents.
    #[tokio::test]
    async fn test_all_contact_agent_ids_dedups_by_agent() {
        let db = projection().await;

        let agent_a = agent(1);
        let agent_b = agent(2);

        db.save_agent_mapping(device(10), agent_a).await.unwrap();
        db.save_agent_mapping(device(11), agent_a).await.unwrap();
        db.save_agent_mapping(device(20), agent_b).await.unwrap();

        db.block_agent(agent_b).await.unwrap();

        assert_eq!(
            db.all_contact_agent_ids().await.unwrap(),
            maplit::btreeset![agent_a, agent_b]
        );
    }

    /// Chat log heads only ever move forward: a replayed (older) operation
    /// never overwrites a newer head.
    #[tokio::test]
    async fn test_chat_log_heads_monotonic() {
        let db = projection().await;
        let topic = *Topic::<kind::Untyped>::new([1; 32]);
        let author = device(10);

        let h3 = Hash::digest(b"op3");
        let h5 = Hash::digest(b"op5");

        let r3 = record_reference(&db, topic, h3, 3).await;
        let r5 = record_reference(&db, topic, h5, 5).await;

        db.record_chat_log_head(topic, author, 3, h3).await.unwrap();
        // Replay of an older op is ignored.
        db.record_chat_log_head(topic, author, 1, Hash::digest(b"op1"))
            .await
            .unwrap();
        let delta = db.ack_delta(topic, device(99)).await.unwrap();
        assert_eq!(
            delta.get(&author),
            Some(&AckedOp {
                reference: r3,
                seq: 3
            })
        );

        db.record_chat_log_head(topic, author, 5, h5).await.unwrap();
        let delta = db.ack_delta(topic, device(99)).await.unwrap();
        assert_eq!(
            delta.get(&author),
            Some(&AckedOp {
                reference: r5,
                seq: 5
            })
        );

        assert_eq!(db.ack_topic_ids().await.unwrap(), vec![topic]);
    }

    /// The per-topic lamport maximum only ever moves forward: a replayed
    /// (lower) counter never overwrites a higher one, topics are independent,
    /// and an unseen topic reads as 0.
    #[tokio::test]
    async fn test_chat_lamports_monotonic() {
        let db = projection().await;
        let topic_a = *Topic::<kind::Untyped>::new([1; 32]);
        let topic_b = *Topic::<kind::Untyped>::new([2; 32]);

        assert_eq!(db.max_chat_lamport(topic_a).await.unwrap(), 0);

        db.record_chat_lamport(topic_a, 3).await.unwrap();
        // Replay of an older message is ignored.
        db.record_chat_lamport(topic_a, 1).await.unwrap();
        assert_eq!(db.max_chat_lamport(topic_a).await.unwrap(), 3);

        db.record_chat_lamport(topic_a, 5).await.unwrap();
        assert_eq!(db.max_chat_lamport(topic_a).await.unwrap(), 5);

        db.record_chat_lamport(topic_b, 2).await.unwrap();
        assert_eq!(db.max_chat_lamport(topic_b).await.unwrap(), 2);
        assert_eq!(db.max_chat_lamport(topic_a).await.unwrap(), 5);
    }

    /// `record_message_ack` folds monotonically per (acker, author);
    /// `recorded_message_ack` reads the fold.
    #[tokio::test]
    async fn test_record_message_ack_change_detection() {
        let db = projection().await;
        let topic = *Topic::<kind::Untyped>::new([1; 32]);
        let (acker, author) = (device(10), device(20));
        let recorded = || db.recorded_message_ack(topic, acker, author);
        let ack = |label: &[u8], seq: SeqNum| AckedOp {
            reference: hash_reference(Hash::digest(label)),
            seq,
        };

        assert_eq!(recorded().await.unwrap(), None);
        db.record_message_ack(topic, acker, author, &ack(b"a", 2))
            .await
            .unwrap();
        assert_eq!(recorded().await.unwrap(), Some(2));
        // Replay of the same ack: the fold stays.
        db.record_message_ack(topic, acker, author, &ack(b"a", 2))
            .await
            .unwrap();
        assert_eq!(recorded().await.unwrap(), Some(2));
        // An older ack never regresses the fold.
        db.record_message_ack(topic, acker, author, &ack(b"old", 1))
            .await
            .unwrap();
        assert_eq!(recorded().await.unwrap(), Some(2));
        // A newer one advances it.
        db.record_message_ack(topic, acker, author, &ack(b"new", 7))
            .await
            .unwrap();
        assert_eq!(recorded().await.unwrap(), Some(7));
    }

    /// `ack_delta` is the per-author gap between the latest processed non-ack
    /// op and what `me` has already acked; `delivered_acks` folds every other
    /// acker, skipping devices of the author's own agent.
    #[tokio::test]
    async fn test_ack_delta_and_delivered_acks() {
        let db = projection().await;
        let topic = *Topic::<kind::Untyped>::new([1; 32]);

        let me = device(1);
        // Author with two devices under one agent, plus an unrelated author.
        let agent_a = agent(2);
        let (author_a, sibling_a) = (device(20), device(21));
        let author_b = device(30);
        db.save_agent_mapping(author_a, agent_a).await.unwrap();
        db.save_agent_mapping(sibling_a, agent_a).await.unwrap();
        db.save_agent_mapping(author_b, agent(3)).await.unwrap();

        let (hash_a, hash_b) = (Hash::digest(b"a4"), Hash::digest(b"b2"));
        let head_a = AckedOp {
            reference: record_reference(&db, topic, hash_a, 4).await,
            seq: 4,
        };
        let head_b = AckedOp {
            reference: record_reference(&db, topic, hash_b, 2).await,
            seq: 2,
        };
        db.record_chat_log_head(topic, author_a, head_a.seq, hash_a)
            .await
            .unwrap();
        db.record_chat_log_head(topic, author_b, head_b.seq, hash_b)
            .await
            .unwrap();
        // My own head must never appear in my delta.
        db.record_chat_log_head(topic, me, 9, Hash::digest(b"mine"))
            .await
            .unwrap();

        let delta = db.ack_delta(topic, me).await.unwrap();
        assert_eq!(
            delta,
            maplit::btreemap![author_a => head_a.clone(), author_b => head_b.clone()]
        );

        // Once I've acked author_a, only author_b remains in the delta.
        db.record_message_ack(topic, me, author_a, &head_a)
            .await
            .unwrap();
        let delta = db.ack_delta(topic, me).await.unwrap();
        assert_eq!(delta, maplit::btreemap![author_b => head_b.clone()]);

        // Delivered: my ack of author_a counts (different agent)...
        let delivered = db.delivered_acks(topic).await.unwrap();
        assert_eq!(delivered, maplit::btreemap![author_a => head_a.clone()]);

        // ...but an ack from the author's own sibling device does not.
        let newer_a = AckedOp {
            reference: hash_reference(Hash::digest(b"a6")),
            seq: 6,
        };
        db.record_message_ack(topic, sibling_a, author_a, &newer_a)
            .await
            .unwrap();
        let delivered = db.delivered_acks(topic).await.unwrap();
        assert_eq!(delivered, maplit::btreemap![author_a => head_a.clone()]);

        // An acker with no agent mapping counts as another agent, and the
        // fold takes the max seq per author across ackers.
        let newest_a = AckedOp {
            reference: hash_reference(Hash::digest(b"a8")),
            seq: 8,
        };
        db.record_message_ack(topic, device(99), author_a, &newest_a)
            .await
            .unwrap();
        db.record_message_ack(topic, device(99), author_b, &head_b)
            .await
            .unwrap();
        let delivered = db.delivered_acks(topic).await.unwrap();
        assert_eq!(
            delivered,
            maplit::btreemap![author_a => newest_a.clone(), author_b => head_b.clone()]
        );
    }

    fn reference(n: u8) -> OpReference {
        OpReference {
            hash_fn: HashFnId::ContentV1,
            digest: vec![n; 32],
        }
    }

    /// Copies of one operation resolve lowest sequence number first, the hash
    /// ordering those that share one, and only within their topic.
    #[tokio::test]
    async fn test_op_reference_copies_resolve_in_a_fixed_order() {
        let db = projection().await;
        let topic = *Topic::<kind::Untyped>::new([1; 32]);
        let other_topic = *Topic::<kind::Untyped>::new([2; 32]);
        let (low, high) = (Hash::from_bytes([1; 32]), Hash::from_bytes([2; 32]));
        let first = Hash::from_bytes([9; 32]);
        let elsewhere = Hash::from_bytes([3; 32]);

        db.add_op_reference(topic, high, reference(7), 5, false)
            .await
            .unwrap();
        db.add_op_reference(topic, low, reference(7), 5, false)
            .await
            .unwrap();
        db.add_op_reference(topic, first, reference(7), 2, false)
            .await
            .unwrap();
        db.add_op_reference(topic, Hash::from_bytes([4; 32]), reference(8), 0, false)
            .await
            .unwrap();
        db.add_op_reference(other_topic, elsewhere, reference(7), 0, false)
            .await
            .unwrap();

        assert_eq!(
            db.resolve_op_reference(topic, &reference(7)).await.unwrap(),
            vec![first, low, high]
        );
        assert_eq!(
            db.resolve_op_reference(topic, &reference(6)).await.unwrap(),
            vec![]
        );
        let copies: Vec<Hash> = db
            .op_references(topic)
            .await
            .unwrap()
            .into_iter()
            .filter_map(|(hash, found)| (found == reference(7)).then_some(hash))
            .collect();
        assert_eq!(copies, vec![first, low, high]);

        assert_eq!(
            db.op_reference(topic, low, HashFnId::ContentV1)
                .await
                .unwrap(),
            Some(reference(7))
        );
        assert_eq!(
            db.op_reference(other_topic, low, HashFnId::ContentV1)
                .await
                .unwrap(),
            None
        );
    }

    /// A delete is validated against the first copy of each target and
    /// tombstones every copy; one unresolved target invalidates it.
    #[tokio::test]
    async fn test_delete_targets_resolve_to_first_copy_and_all_copies() {
        let db = projection().await;
        let topic = *Topic::<kind::Untyped>::new([1; 32]);
        let (original, republished) = (Hash::from_bytes([5; 32]), Hash::from_bytes([1; 32]));
        let edit = Hash::from_bytes([6; 32]);
        db.add_op_reference(topic, republished, reference(7), 4, false)
            .await
            .unwrap();
        db.add_op_reference(topic, original, reference(7), 1, false)
            .await
            .unwrap();
        db.add_op_reference(topic, edit, reference(8), 2, false)
            .await
            .unwrap();

        let (canonical, copies) = db
            .resolve_delete_targets(topic, &maplit::btreeset![reference(7), reference(8)])
            .await
            .unwrap();
        assert_eq!(canonical, maplit::btreeset![original, edit]);
        assert_eq!(copies, maplit::btreeset![original, republished, edit]);

        let unresolved = db
            .resolve_delete_targets(topic, &maplit::btreeset![reference(7), reference(9)])
            .await;
        assert!(matches!(unresolved, Err(ProjectionError::InvalidOp(_))));
    }

    /// A tombstone on one copy of an edit's target is on every copy of it.
    #[tokio::test]
    async fn test_tombstoned_copy_covers_every_copy() {
        let db = projection().await;
        let topic = *Topic::<kind::Untyped>::new([1; 32]);
        let (original, republished) = (Hash::from_bytes([5; 32]), Hash::from_bytes([1; 32]));
        db.add_op_reference(topic, original, reference(7), 1, false)
            .await
            .unwrap();
        db.add_op_reference(topic, republished, reference(7), 4, false)
            .await
            .unwrap();
        assert_eq!(
            db.tombstoned_copy(topic, &reference(7)).await.unwrap(),
            None
        );

        db.add_tombstone(topic, republished, TombstoneReason::DeletedForMe)
            .await
            .unwrap();
        assert_eq!(
            db.tombstoned_copy(topic, &reference(7)).await.unwrap(),
            Some((original, TombstoneReason::DeletedForMe))
        );
    }

    #[tokio::test]
    async fn tombstones_follow_the_reference() {
        let dir = tempfile::tempdir().unwrap();
        let pool = create_sqlite_pool(
            dir.path().join("test_tombstones.db"),
            &sqlite_gate::SqliteGate::default(),
        )
        .await
        .unwrap()
        .pool()
        .clone();
        let db = OpProjection::new(pool.clone()).await.unwrap();

        let topic_a = *Topic::<kind::Untyped>::new([1; 32]);
        let topic_b = *Topic::<kind::Untyped>::new([2; 32]);
        let hash1 = Hash::digest(b"op1");
        let hash2 = Hash::digest(b"op2");
        let unprocessed = Hash::digest(b"op3");
        record_reference(&db, topic_a, hash1, 0).await;
        record_reference(&db, topic_a, hash2, 1).await;

        assert!(!db.is_tombstoned(topic_a, hash1).await.unwrap());

        db.add_tombstone(topic_a, hash1, TombstoneReason::DeletedForEveryone)
            .await
            .unwrap();
        db.add_tombstone(topic_a, hash2, TombstoneReason::DeletedForMe)
            .await
            .unwrap();
        // Adding the same hash again is idempotent.
        db.add_tombstone(topic_a, hash1, TombstoneReason::DeletedForEveryone)
            .await
            .unwrap();

        assert_eq!(
            db.tombstone_reason(topic_a, hash1).await.unwrap(),
            Some(TombstoneReason::DeletedForEveryone)
        );
        assert_eq!(
            db.tombstone_reason(topic_a, hash2).await.unwrap(),
            Some(TombstoneReason::DeletedForMe)
        );
        assert!(!db.is_tombstoned(topic_a, unprocessed).await.unwrap());

        // A topic only lists the tombstoned operations that were processed
        // in it, and a copy processed later is tombstoned right away.
        assert!(db.tombstoned_hashes(topic_b).await.unwrap().is_empty());
        record_reference(&db, topic_b, hash1, 0).await;
        assert_eq!(
            db.tombstoned_hashes(topic_b).await.unwrap(),
            maplit::btreeset![hash1]
        );

        // A reference can be tombstoned before any operation it names is
        // processed.
        db.add_reference_tombstone(&hash_reference(unprocessed), TombstoneReason::DeletedForMe)
            .await
            .unwrap();
        record_reference(&db, topic_b, unprocessed, 1).await;
        assert_eq!(
            db.tombstone_reason(topic_b, unprocessed).await.unwrap(),
            Some(TombstoneReason::DeletedForMe)
        );

        // Delete-for-me always wins: it upgrades an existing delete-for-everyone,
        // and a later delete-for-everyone never downgrades it back.
        db.add_tombstone(topic_a, hash1, TombstoneReason::DeletedForMe)
            .await
            .unwrap();
        assert_eq!(
            db.tombstone_reason(topic_a, hash1).await.unwrap(),
            Some(TombstoneReason::DeletedForMe)
        );
        db.add_tombstone(topic_a, hash1, TombstoneReason::DeletedForEveryone)
            .await
            .unwrap();
        assert_eq!(
            db.tombstone_reason(topic_a, hash1).await.unwrap(),
            Some(TombstoneReason::DeletedForMe)
        );

        assert_eq!(
            db.tombstoned_hashes(topic_a).await.unwrap(),
            maplit::btreeset![hash1, hash2]
        );

        // Tombstones persist across reopening the database.
        drop(db);
        pool.close().await;

        let pool = create_sqlite_pool(
            dir.path().join("test_tombstones.db"),
            &sqlite_gate::SqliteGate::default(),
        )
        .await
        .unwrap()
        .pool()
        .clone();
        let db = OpProjection::new(pool).await.unwrap();
        assert!(db.is_tombstoned(topic_a, hash1).await.unwrap());
        assert_eq!(
            db.tombstoned_hashes(topic_a).await.unwrap(),
            maplit::btreeset![hash1, hash2]
        );
    }
}
