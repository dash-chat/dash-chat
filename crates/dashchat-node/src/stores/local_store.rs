use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use p2panda::Credentials;
use p2panda_core::Hash;
use p2panda_core::cbor::{decode_cbor, encode_cbor};
use p2panda_encryption::Rng;
use p2panda_encryption::crypto::x25519::SecretKey;
use sqlx::SqlitePool;

use crate::{
    contact::InboxTopic,
    topic::{AutoRegisteredTopic, kind},
    *,
};

const PRIVATE_KEY_KEY: &str = "private_key";
const IDENTITY_SECRET_KEY: &str = "identity_secret";
const AGENT_ID_KEY: &str = "agent_id";
const DEVICE_GROUP_TOPIC_KEY: &str = "device_group_topic";

/// Distinguishes the roles an inbox topic can play for this node.
///
/// Through a normal flow between Alice and Bob, the roles show
/// up in the following order:
///
/// - Alice creates a QR code for inbox X as role `Advertised`
/// - Bob scans, then:
///     - Bob creates inbox Y as role `Reply`
///     - Bob creates the direct chat space S, with only himself in it
///     - Bob publishes ContactRequest (declaring Y and S) to X
///     - Bob registers X as role `Requested`
/// - Alice receives ContactRequest on X
/// - Alice accepts the request (either via UI or mutual request) and:
///     - Alice publishes ContactRequestAccept to Y, with her key bundle
///     - Alice registers Y as role `Accepted`
///     - Alice subscribes to S
/// - Bob receives ContactRequestAccept on Y and admits Alice to S, finishing
///   contact request flow
/// - Bob drops X
///
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[repr(i64)]
enum InboxRole {
    /// An inbox we advertise in our QR code and receive contact requests on.
    ///
    /// The QR creator's own inbox.
    Advertised = 0,
    /// A private inbox we minted while scanning someone's QR, used only to
    /// receive their `ContactRequestAccept`. Never pruned: a late acceptance —
    /// possibly of an older request, after a re-scan — is matched by topic
    /// whatever its expiry, so pruning one would strand that request.
    ///
    /// The QR scanner's own inbox.
    Reply = 1,
    /// A requester's private reply inbox that we published our
    /// `ContactRequestAccept` into. Kept subscribed across restarts until the
    /// code expires, so a requester that only reaches us directly can still
    /// sync it from us.
    ///
    /// The QR creator's subscription to the scanner's inbox.
    Accepted = 2,
    /// The advertised inbox of a device whose QR we scanned, where our
    /// `ContactRequest` lives. Restored at startup until they become a contact
    /// or the code expires, so a request that didn't sync before a restart still
    /// reaches them.
    ///
    /// The QR scanner's subscription to the creator's inbox.
    Requested = 3,
}

const MIGRATIONS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS identity (
        key TEXT PRIMARY KEY,
        value BLOB NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS subscribed_spaces (
        topic_id BLOB PRIMARY KEY
    )",
    "CREATE TABLE IF NOT EXISTS active_inboxes (
        topic_id BLOB NOT NULL PRIMARY KEY,
        expires_at_nanos INTEGER NOT NULL,
        role INTEGER NOT NULL DEFAULT 0,
        expected_ack_author BLOB NULL
    )",
    // unfetched_blob_hashes was superseded by mailboxes-manager's
    // mailbox_unfetched_blobs; old dev databases may still carry it.
    "CREATE TABLE IF NOT EXISTS extension_processed_operations (
        hash BLOB PRIMARY KEY,
        topic_id BLOB NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS created_direct_chat_spaces (
        peer_device_id BLOB PRIMARY KEY,
        space_id BLOB NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS preaccept_logs (
        inbox_topic_id BLOB NOT NULL,
        sender_device_id BLOB NOT NULL,
        recipient_device_id BLOB NOT NULL,
        chat_id BLOB NOT NULL,
        PRIMARY KEY (inbox_topic_id, sender_device_id, chat_id)
    )",
    "CREATE TABLE IF NOT EXISTS accepted_direct_chats (
        peer_device_id BLOB PRIMARY KEY,
        space_id BLOB NOT NULL
    )",
];

fn bytes32(bytes: Vec<u8>, column: &str) -> anyhow::Result<[u8; 32]> {
    bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("{column} is not 32 bytes"))
}

#[derive(Clone, Debug)]
pub struct NodeKeys {
    pub private_key: SigningKey,
    /// X25519 secret used for key agreement in p2panda-encryption. Paired with
    /// `private_key` it forms this device's p2panda [`Credentials`].
    pub identity_secret: SecretKey,
    pub agent_id: AgentId,
}

impl NodeKeys {
    pub fn device_id(&self) -> DeviceId {
        DeviceId::from(self.private_key.verifying_key())
    }

    pub fn credentials(&self) -> Credentials {
        Credentials::from_keys(self.private_key.clone(), self.identity_secret.clone())
    }
}

/// One direction of a direct chat before it is accepted: the log on `inbox`
/// in which `sender` writes to `recipient`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreacceptLog {
    pub inbox: Topic<kind::Inbox>,
    pub sender: DeviceId,
    pub recipient: DeviceId,
}

impl PreacceptLog {
    pub fn path(&self) -> String {
        crate::topic::preaccept_log_path(self.sender, self.recipient)
    }

    pub fn log_id(&self) -> crate::LogId {
        crate::topic::preaccept_log_id(self.inbox, self.sender, self.recipient).into()
    }
}

/// The [`LocalStore`] stores only information that is specific to the operation of this device.
/// It is completely independent and orthogonal to the [`crate::stores::OpStore`] and [`crate::stores::OpProjection`].
/// If data doesn't belong in a log to be synced with other devices (including in one's own device group),
/// it probably belongs here.
#[derive(Clone)]
pub struct LocalStore {
    pool: SqlitePool,
}

impl LocalStore {
    pub async fn new(pool: SqlitePool) -> anyhow::Result<Self> {
        for sql in MIGRATIONS {
            sqlx::query(*sql).execute(&pool).await?;
        }

        let store = Self { pool };
        store.ensure_initialized().await?;
        Ok(store)
    }

    /// Gracefully close all SQLite connections so the database file handles are released.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// If the database is not initialized, initialize with random keys
    async fn ensure_initialized(&self) -> anyhow::Result<()> {
        let mut tx = self.pool.begin().await?;
        let existing: Option<(Vec<u8>,)> =
            sqlx::query_as("SELECT value FROM identity WHERE key = ?")
                .bind(PRIVATE_KEY_KEY)
                .fetch_optional(&mut *tx)
                .await?;
        if existing.is_none() {
            let private_key = SigningKey::generate();
            let agent_id = AgentId::from(ActorId::from(SigningKey::generate().verifying_key()));
            sqlx::query("INSERT INTO identity (key, value) VALUES (?, ?)")
                .bind(PRIVATE_KEY_KEY)
                .bind(private_key.as_bytes().to_vec())
                .execute(&mut *tx)
                .await?;
            sqlx::query("INSERT INTO identity (key, value) VALUES (?, ?)")
                .bind(IDENTITY_SECRET_KEY)
                .bind(encode_cbor(&SecretKey::from_rng(&Rng::default())?)?)
                .execute(&mut *tx)
                .await?;
            sqlx::query("INSERT INTO identity (key, value) VALUES (?, ?)")
                .bind(AGENT_ID_KEY)
                .bind(agent_id.as_bytes().to_vec())
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn node_keys(&self) -> anyhow::Result<NodeKeys> {
        Ok(NodeKeys {
            private_key: self.private_key().await?,
            identity_secret: self.identity_secret().await?,
            agent_id: self.agent_id().await?,
        })
    }

    pub async fn subscribed_spaces(&self) -> anyhow::Result<BTreeSet<TopicId>> {
        let rows: Vec<(Topic<kind::Untyped>,)> =
            sqlx::query_as("SELECT topic_id FROM subscribed_spaces")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(id,)| *id).collect())
    }

    /// Whether we subscribed to `topic` as a space rather than a plain stream.
    // TODO: consider newtypes/marker types for topics, moving this into the type system.
    pub async fn is_space(&self, topic: TopicId) -> anyhow::Result<bool> {
        let row: Option<(i64,)> =
            sqlx::query_as("SELECT 1 FROM subscribed_spaces WHERE topic_id = ?")
                .bind(topic.as_bytes().to_vec())
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.is_some())
    }

    /// Record that this node participates in a space, so startup rejoins it.
    ///
    /// Contract of a row: startup joins the topic (`Node::initialize_space`) and never
    /// creates it. A row written by a create means p2panda already holds the space; a
    /// row written by a join may precede the space's control messages, which p2panda
    /// allows. No further setup is needed for a space with a row.
    ///
    /// This store and p2panda's store are separate SQLite databases, so no transaction
    /// spans both. A join (`Node::register_and_join_space`) writes the row first and is
    /// safe to repeat after a failure at any step. A create
    /// (`Node::create_and_register_space`) writes it after p2panda made the space.
    pub async fn register_space_as_subscribed<K: AutoRegisteredTopic>(
        &self,
        topic: Topic<K>,
    ) -> anyhow::Result<()> {
        sqlx::query("INSERT OR IGNORE INTO subscribed_spaces (topic_id) VALUES (?)")
            .bind(topic.to_vec())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Reads pick a topic's message log by its row (`Node::app_message_log_id`), so
    /// without it the topic's messages are no longer found.
    pub async fn register_topic_as_unsubscribed<K: AutoRegisteredTopic>(
        &self,
        topic: Topic<K>,
    ) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM subscribed_spaces WHERE topic_id = ?")
            .bind(topic.to_vec())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn private_key(&self) -> anyhow::Result<SigningKey> {
        let row: Option<(Vec<u8>,)> = sqlx::query_as("SELECT value FROM identity WHERE key = ?")
            .bind(PRIVATE_KEY_KEY)
            .fetch_optional(&self.pool)
            .await?;
        let (bytes,) = row.ok_or_else(|| anyhow::anyhow!("Private key field not found"))?;
        let arr: [u8; 32] = bytes32(bytes, "identity.private_key")?;
        Ok(SigningKey::from_bytes(&arr))
    }

    pub async fn identity_secret(&self) -> anyhow::Result<SecretKey> {
        let row: Option<(Vec<u8>,)> = sqlx::query_as("SELECT value FROM identity WHERE key = ?")
            .bind(IDENTITY_SECRET_KEY)
            .fetch_optional(&self.pool)
            .await?;
        let (bytes,) = row.ok_or_else(|| anyhow::anyhow!("Identity secret field not found"))?;
        Ok(decode_cbor(bytes.as_slice())?)
    }

    pub async fn device_id(&self) -> anyhow::Result<DeviceId> {
        Ok(DeviceId::from(self.private_key().await?.verifying_key()))
    }

    pub async fn agent_id(&self) -> anyhow::Result<AgentId> {
        let row: Option<(Vec<u8>,)> = sqlx::query_as("SELECT value FROM identity WHERE key = ?")
            .bind(AGENT_ID_KEY)
            .fetch_optional(&self.pool)
            .await?;
        let (bytes,) = row.ok_or_else(|| anyhow::anyhow!("Agent ID field not found"))?;
        let arr: [u8; 32] = bytes32(bytes, "identity.agent_id")?;
        Ok(AgentId::from(crate::ActorId::from_bytes(&arr)?))
    }

    /// The space holding this node's private device group, once it has been created.
    pub async fn device_group_topic(&self) -> anyhow::Result<Option<DeviceGroupId>> {
        let row: Option<(Vec<u8>,)> = sqlx::query_as("SELECT value FROM identity WHERE key = ?")
            .bind(DEVICE_GROUP_TOPIC_KEY)
            .fetch_optional(&self.pool)
            .await?;
        let Some((bytes,)) = row else {
            return Ok(None);
        };
        let arr = bytes32(bytes, "identity.device_group_topic")?;
        Ok(Some(DeviceGroupId::new(arr)))
    }

    /// Keep `topic` as the device group's space unless one is kept already,
    /// and return the one that is.
    pub async fn set_device_group_topic(
        &self,
        topic: DeviceGroupId,
    ) -> anyhow::Result<DeviceGroupId> {
        sqlx::query("INSERT OR IGNORE INTO identity (key, value) VALUES (?, ?)")
            .bind(DEVICE_GROUP_TOPIC_KEY)
            .bind(topic.to_vec())
            .execute(&self.pool)
            .await?;
        self.device_group_topic()
            .await?
            .ok_or_else(|| anyhow::anyhow!("the device group topic was not stored"))
    }

    /// The space we created for a direct chat with `peer`. Kept here because
    /// the projection only learns of it from our contact request, which may
    /// not have been published.
    pub async fn created_direct_chat_space(
        &self,
        peer: DeviceId,
    ) -> anyhow::Result<Option<ChatId>> {
        let row: Option<(Vec<u8>,)> = sqlx::query_as(
            "SELECT space_id FROM created_direct_chat_spaces WHERE peer_device_id = ?",
        )
        .bind(peer)
        .fetch_optional(&self.pool)
        .await?;
        let Some((bytes,)) = row else {
            return Ok(None);
        };
        let arr = bytes32(bytes, "created_direct_chat_spaces.space_id")?;
        Ok(Some(ChatId::from_topic_id(TopicId::from(arr))))
    }

    pub async fn set_created_direct_chat_space(
        &self,
        peer: DeviceId,
        space: ChatId,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT OR REPLACE INTO created_direct_chat_spaces (peer_device_id, space_id) VALUES (?, ?)",
        )
        .bind(peer)
        .bind(space.to_vec())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Record the space our direct chat with `peer` settled on when the
    /// contact request was accepted. False when it was recorded already.
    pub async fn record_accepted_direct_chat(
        &self,
        peer: DeviceId,
        space: ChatId,
    ) -> anyhow::Result<bool> {
        if self.accepted_direct_chat(peer).await? == Some(space) {
            return Ok(false);
        }
        sqlx::query(
            "INSERT OR REPLACE INTO accepted_direct_chats (peer_device_id, space_id) VALUES (?, ?)",
        )
        .bind(peer)
        .bind(space.to_vec())
        .execute(&self.pool)
        .await?;
        Ok(true)
    }

    pub async fn accepted_direct_chat(&self, peer: DeviceId) -> anyhow::Result<Option<ChatId>> {
        let row: Option<(Vec<u8>,)> =
            sqlx::query_as("SELECT space_id FROM accepted_direct_chats WHERE peer_device_id = ?")
                .bind(peer)
                .fetch_optional(&self.pool)
                .await?;
        let Some((bytes,)) = row else {
            return Ok(None);
        };
        let arr = bytes32(bytes, "accepted_direct_chats.space_id")?;
        Ok(Some(ChatId::from_topic_id(TopicId::from(arr))))
    }

    /// Remember a preaccept log we write or read, as part of `chat_id`.
    pub async fn record_preaccept_log(
        &self,
        chat_id: ChatId,
        log: PreacceptLog,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT OR IGNORE INTO preaccept_logs (inbox_topic_id, sender_device_id, recipient_device_id, chat_id) VALUES (?, ?, ?, ?)",
        )
        .bind(log.inbox)
        .bind(log.sender)
        .bind(log.recipient)
        .bind(chat_id.to_vec())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The preaccept logs of a direct chat: ours and the peer's, if any.
    pub async fn preaccept_logs(&self, chat_id: ChatId) -> anyhow::Result<Vec<PreacceptLog>> {
        let rows: Vec<(Topic<kind::Untyped>, DeviceId, DeviceId)> = sqlx::query_as(
            "SELECT inbox_topic_id, sender_device_id, recipient_device_id FROM preaccept_logs WHERE chat_id = ?",
        )
        .bind(chat_id.to_vec())
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(inbox, sender, recipient)| PreacceptLog {
                inbox: inbox.upcast(),
                sender,
                recipient,
            })
            .collect())
    }

    /// Who `sender` writes to in its preaccept log on `inbox`.
    pub async fn preaccept_recipient(
        &self,
        inbox: TopicId,
        sender: DeviceId,
    ) -> anyhow::Result<Option<DeviceId>> {
        let row: Option<(DeviceId,)> = sqlx::query_as(
            "SELECT recipient_device_id FROM preaccept_logs WHERE inbox_topic_id = ? AND sender_device_id = ?",
        )
        .bind(inbox.as_bytes().to_vec())
        .bind(sender)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(recipient,)| recipient))
    }

    pub async fn get_advertised_inbox_topics(&self) -> anyhow::Result<BTreeSet<InboxTopic>> {
        self.get_inbox_topics(InboxRole::Advertised).await
    }

    /// Record that the push extension processed `hash`, for the app to process
    /// it too (see [`crate::NodeConfig::record_processed_operations`]).
    pub async fn record_extension_processed_operation(
        &self,
        hash: Hash,
        topic: TopicId,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT OR IGNORE INTO extension_processed_operations (hash, topic_id) VALUES (?, ?)",
        )
        .bind(hash.as_bytes().to_vec())
        .bind(topic.as_bytes().to_vec())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn extension_processed_operations(&self) -> anyhow::Result<Vec<(Hash, TopicId)>> {
        let rows: Vec<(Vec<u8>, Topic<kind::Untyped>)> =
            sqlx::query_as("SELECT hash, topic_id FROM extension_processed_operations")
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter()
            .map(|(hash, topic)| {
                Ok((
                    Hash::from_bytes(bytes32(hash, "extension_processed_operations.hash")?),
                    *topic,
                ))
            })
            .collect()
    }

    pub async fn forget_extension_processed_operation(&self, hash: &Hash) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM extension_processed_operations WHERE hash = ?")
            .bind(hash.as_bytes().to_vec())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Reply inbox topics this node created for a specific contact exchange and
    /// is awaiting a `ContactRequestAccept` on. Kept separate from advertised
    /// inboxes so the frontend's contact-request scan only looks at inboxes
    /// meant to receive requests, not our own private reply channels.
    pub async fn get_reply_inbox_topics(&self) -> anyhow::Result<BTreeSet<InboxTopic>> {
        self.get_inbox_topics(InboxRole::Reply).await
    }

    pub async fn get_reply_inbox_topics_with_author(
        &self,
    ) -> anyhow::Result<Vec<(InboxTopic, DeviceId)>> {
        self.get_inbox_topics_with_author(InboxRole::Reply).await
    }

    async fn get_inbox_topics_with_author(
        &self,
        role: InboxRole,
    ) -> anyhow::Result<Vec<(InboxTopic, DeviceId)>> {
        let rows: Vec<(Topic<kind::Untyped>, i64, DeviceId)> = sqlx::query_as(
            "SELECT topic_id, expires_at_nanos, expected_ack_author FROM active_inboxes WHERE role = ?",
        )
        .bind(role)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(topic, nanos, author)| {
                (
                    InboxTopic {
                        expires_at: DateTime::from_timestamp_nanos(nanos),
                        topic: topic.upcast::<kind::Inbox>(),
                    },
                    author,
                )
            })
            .collect())
    }

    async fn get_inbox_topics(&self, role: InboxRole) -> anyhow::Result<BTreeSet<InboxTopic>> {
        let rows: Vec<(Topic<kind::Untyped>, i64)> =
            sqlx::query_as("SELECT topic_id, expires_at_nanos FROM active_inboxes WHERE role = ?")
                .bind(role)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .map(|(topic, nanos)| InboxTopic {
                expires_at: DateTime::from_timestamp_nanos(nanos),
                topic: topic.upcast::<kind::Inbox>(),
            })
            .collect())
    }

    pub async fn add_active_inbox_topic(&self, inbox_topic: InboxTopic) -> anyhow::Result<()> {
        self.add_inbox_topic(inbox_topic, InboxRole::Advertised)
            .await
    }

    pub async fn get_accepted_inbox_topics_with_requester(
        &self,
    ) -> anyhow::Result<Vec<(InboxTopic, DeviceId)>> {
        self.get_inbox_topics_with_author(InboxRole::Accepted).await
    }

    pub async fn add_accepted_inbox_topic(
        &self,
        inbox_topic: InboxTopic,
        requester: DeviceId,
    ) -> anyhow::Result<()> {
        self.add_inbox_topic_with_author(inbox_topic, InboxRole::Accepted, requester)
            .await
    }

    pub async fn is_known_inbox_topic(&self, topic: TopicId) -> anyhow::Result<bool> {
        let row: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM active_inboxes WHERE topic_id = ?")
            .bind(topic.as_bytes().to_vec())
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.is_some())
    }

    pub async fn add_reply_inbox_topic(
        &self,
        inbox_topic: InboxTopic,
        expected_ack_author: DeviceId,
    ) -> anyhow::Result<()> {
        self.add_inbox_topic_with_author(inbox_topic, InboxRole::Reply, expected_ack_author)
            .await
    }

    pub async fn add_requested_inbox_topic(
        &self,
        inbox_topic: InboxTopic,
        inbox_owner: DeviceId,
    ) -> anyhow::Result<()> {
        self.add_inbox_topic_with_author(inbox_topic, InboxRole::Requested, inbox_owner)
            .await
    }

    async fn add_inbox_topic_with_author(
        &self,
        inbox_topic: InboxTopic,
        role: InboxRole,
        author: DeviceId,
    ) -> anyhow::Result<()> {
        let nanos = inbox_topic
            .expires_at
            .timestamp_nanos_opt()
            .unwrap_or(0)
            .max(0);
        sqlx::query(
            "INSERT OR REPLACE INTO active_inboxes (topic_id, expires_at_nanos, role, expected_ack_author) VALUES (?, ?, ?, ?)",
        )
        .bind(inbox_topic.topic.to_vec())
        .bind(nanos)
        .bind(role)
        .bind(author)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_requested_inbox_topics_with_owner(
        &self,
    ) -> anyhow::Result<Vec<(InboxTopic, DeviceId)>> {
        self.get_inbox_topics_with_author(InboxRole::Requested)
            .await
    }

    pub async fn remove_requested_inbox_topics_of(
        &self,
        inbox_owner: DeviceId,
    ) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM active_inboxes WHERE expected_ack_author = ? AND role = ?")
            .bind(inbox_owner)
            .bind(InboxRole::Requested)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn prune_expired_requested_inbox_topics(&self) -> anyhow::Result<()> {
        self.prune_expired_inbox_topics(InboxRole::Requested).await
    }

    pub async fn prune_expired_accepted_inbox_topics(&self) -> anyhow::Result<()> {
        self.prune_expired_inbox_topics(InboxRole::Accepted).await
    }

    async fn prune_expired_inbox_topics(&self, role: InboxRole) -> anyhow::Result<()> {
        let nanos = Utc::now().timestamp_nanos_opt().unwrap_or(0).max(0);
        sqlx::query("DELETE FROM active_inboxes WHERE expires_at_nanos < ? AND role = ?")
            .bind(nanos)
            .bind(role)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn has_unexpired_requested_inbox_for(
        &self,
        inbox_owner: DeviceId,
    ) -> anyhow::Result<bool> {
        let nanos = Utc::now().timestamp_nanos_opt().unwrap_or(0).max(0);
        let row: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM active_inboxes WHERE expected_ack_author = ? AND role = ? AND expires_at_nanos >= ?",
        )
        .bind(inbox_owner)
        .bind(InboxRole::Requested)
        .bind(nanos)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.is_some())
    }

    pub async fn has_unexpired_reply_inbox_for(&self, device_id: DeviceId) -> anyhow::Result<bool> {
        let nanos = Utc::now().timestamp_nanos_opt().unwrap_or(0).max(0);
        let row: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM active_inboxes WHERE expected_ack_author = ? AND role = ? AND expires_at_nanos >= ?",
        )
        .bind(device_id)
        .bind(InboxRole::Reply)
        .bind(nanos)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.is_some())
    }

    pub async fn get_reply_inbox_expected_ack_author(
        &self,
        topic: TopicId,
    ) -> anyhow::Result<Option<DeviceId>> {
        let row: Option<(DeviceId,)> = sqlx::query_as(
            "SELECT expected_ack_author FROM active_inboxes WHERE topic_id = ? AND role = ?",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(InboxRole::Reply)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(id,)| id))
    }

    async fn add_inbox_topic(
        &self,
        inbox_topic: InboxTopic,
        role: InboxRole,
    ) -> anyhow::Result<()> {
        let nanos = inbox_topic
            .expires_at
            .timestamp_nanos_opt()
            .unwrap_or(0)
            .max(0);
        sqlx::query(
            "INSERT OR REPLACE INTO active_inboxes (topic_id, expires_at_nanos, role) VALUES (?, ?, ?)",
        )
        .bind(inbox_topic.topic.to_vec())
        .bind(nanos)
        .bind(role)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::{stores::create_sqlite_pool, topic::Topic};
    use chrono::{Duration, Utc};

    #[tokio::test]
    async fn test_initialize_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let pool = create_sqlite_pool(
            dir.path().join("test_initialize_random.db"),
            &sqlite_gate::SqliteGate::default(),
        )
        .await
        .unwrap()
        .pool()
        .clone();
        let store = LocalStore::new(pool.clone()).await.unwrap();
        let private_key = store.private_key().await.unwrap();
        let agent_id = store.agent_id().await.unwrap();
        store.ensure_initialized().await.unwrap();
        assert_eq!(
            store.private_key().await.unwrap().as_bytes(),
            private_key.as_bytes()
        );
        assert_eq!(store.agent_id().await.unwrap(), agent_id);

        drop(store);
        pool.close().await;

        let pool = create_sqlite_pool(
            dir.path().join("test_initialize_random.db"),
            &sqlite_gate::SqliteGate::default(),
        )
        .await
        .unwrap()
        .pool()
        .clone();
        let store = LocalStore::new(pool).await.unwrap();
        assert_eq!(
            store.private_key().await.unwrap().as_bytes(),
            private_key.as_bytes()
        );
        assert_eq!(store.agent_id().await.unwrap(), agent_id);
    }

    #[tokio::test]
    async fn test_requested_inbox_topics_end_on_expiry_or_contact() {
        let dir = tempfile::tempdir().unwrap();
        let pool = create_sqlite_pool(
            dir.path().join("test_requested_inbox_topics.db"),
            &sqlite_gate::SqliteGate::default(),
        )
        .await
        .unwrap()
        .pool()
        .clone();
        let store = LocalStore::new(pool).await.unwrap();

        let now = Utc::now();
        let alice = DeviceId::from(p2panda::SigningKey::from_bytes(&[1; 32]).verifying_key());
        let carol = DeviceId::from(p2panda::SigningKey::from_bytes(&[2; 32]).verifying_key());
        let expired = InboxTopic {
            expires_at: now - Duration::days(1),
            topic: Topic::new([1; 32]),
        };
        let from_alice = InboxTopic {
            expires_at: now + Duration::days(1),
            topic: Topic::new([2; 32]),
        };
        let from_carol = InboxTopic {
            expires_at: now + Duration::days(1),
            topic: Topic::new([3; 32]),
        };
        store
            .add_requested_inbox_topic(expired, alice)
            .await
            .unwrap();
        store
            .add_requested_inbox_topic(from_alice.clone(), alice)
            .await
            .unwrap();
        store
            .add_requested_inbox_topic(from_carol.clone(), carol)
            .await
            .unwrap();
        // The reply inbox minted for the same exchange shares the author
        // column, and must outlive both the prune and the removal.
        let expired_reply_to_alice = InboxTopic {
            expires_at: now - Duration::days(1),
            topic: Topic::new([4; 32]),
        };
        store
            .add_reply_inbox_topic(expired_reply_to_alice, alice)
            .await
            .unwrap();
        let expired_advertised = InboxTopic {
            expires_at: now - Duration::days(1),
            topic: Topic::new([6; 32]),
        };
        store
            .add_active_inbox_topic(expired_advertised.clone())
            .await
            .unwrap();
        let expired_accepted_from_alice = InboxTopic {
            expires_at: now - Duration::days(1),
            topic: Topic::new([7; 32]),
        };
        store
            .add_accepted_inbox_topic(expired_accepted_from_alice.clone(), alice)
            .await
            .unwrap();
        let requested_topics = || async {
            store
                .get_requested_inbox_topics_with_owner()
                .await
                .unwrap()
                .into_iter()
                .map(|(topic, _)| topic)
                .collect::<BTreeSet<_>>()
        };

        let dave = DeviceId::from(p2panda::SigningKey::from_bytes(&[3; 32]).verifying_key());
        let expired_to_dave = InboxTopic {
            expires_at: now - Duration::days(1),
            topic: Topic::new([5; 32]),
        };
        store
            .add_requested_inbox_topic(expired_to_dave, dave)
            .await
            .unwrap();
        assert!(
            store
                .has_unexpired_requested_inbox_for(alice)
                .await
                .unwrap()
        );
        assert!(!store.has_unexpired_requested_inbox_for(dave).await.unwrap());

        store.prune_expired_requested_inbox_topics().await.unwrap();
        assert_eq!(
            requested_topics().await,
            maplit::btreeset![from_alice, from_carol.clone()]
        );
        assert_eq!(
            store
                .get_reply_inbox_topics_with_author()
                .await
                .unwrap()
                .len(),
            1
        );

        assert!(!store.has_unexpired_reply_inbox_for(alice).await.unwrap());

        store.remove_requested_inbox_topics_of(alice).await.unwrap();
        assert_eq!(
            requested_topics().await,
            maplit::btreeset![from_carol.clone()]
        );
        assert_eq!(
            store
                .get_reply_inbox_topics_with_author()
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store.get_advertised_inbox_topics().await.unwrap(),
            maplit::btreeset![expired_advertised.clone()]
        );
        assert_eq!(
            store
                .get_accepted_inbox_topics_with_requester()
                .await
                .unwrap(),
            vec![(expired_accepted_from_alice, alice)]
        );

        store.prune_expired_accepted_inbox_topics().await.unwrap();
        assert!(
            store
                .get_accepted_inbox_topics_with_requester()
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(requested_topics().await, maplit::btreeset![from_carol]);
        assert_eq!(
            store
                .get_reply_inbox_topics_with_author()
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store.get_advertised_inbox_topics().await.unwrap(),
            maplit::btreeset![expired_advertised]
        );
    }
}
