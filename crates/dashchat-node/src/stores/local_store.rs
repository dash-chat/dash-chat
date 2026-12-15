use super::held_topic::HeldTopic;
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
///     - Bob publishes ContactRequest (declaring Y) to X
///     - Bob registers X as role `Requested`
/// - Alice receives ContactRequest on X
/// - Alice accepts the request (either via UI or mutual request) and:
///     - Alice creates the direct chat space S, with herself and Bob in it
///     - Alice publishes ContactRequestAccept (declaring S) to Y
///     - Alice registers Y as role `Accepted`
/// - Bob receives ContactRequestAccept on Y and subscribes to S, finishing
///   contact request flow
/// - Bob drops X
///
/// If Alice also scanned Bob's code before accepting, the two requests cross.
/// One of the two then accepts the other's request as above without a tap in
/// the UI, and their own request stays unanswered.
///
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[repr(i64)]
pub enum InboxRole {
    /// An inbox we advertise in our QR code and receive contact requests on.
    ///
    /// The QR creator's own inbox.
    Advertised = 0x20,
    /// A private inbox we minted while scanning someone's QR, used only to
    /// receive their `ContactRequestAccept`. Never pruned: a late acceptance —
    /// possibly of an older request, after a re-scan — is matched by topic
    /// whatever its expiry, so pruning one would strand that request.
    ///
    /// The QR scanner's own inbox.
    Reply = 0x21,
    /// A requester's private reply inbox that we publish our
    /// `ContactRequestAccept` into. Kept subscribed across restarts until the
    /// code expires, so a requester that only reaches us directly can still
    /// sync it from us.
    ///
    /// The QR creator's subscription to the scanner's inbox.
    Accepted = 0x22,
    /// The advertised inbox of a device whose QR we scanned, where our
    /// `ContactRequest` lives. Restored at startup until they become a contact
    /// or the code expires, so a request that didn't sync before a restart still
    /// reaches them.
    ///
    /// The QR scanner's subscription to the creator's inbox.
    Requested = 0x23,
}

/// The highest number a [`SpaceRole`] may take. Queries tell a space's row in
/// `topics` by its role being no higher.
const MAX_SPACE_ROLE: i64 = 0x1F;

/// What a space we subscribed to is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[repr(i64)]
pub enum SpaceRole {
    DeviceGroup = 0x00,
    DirectChat = 0x01,
    GroupChat = 0x02,
}

/// What a topic we hold is for. Written before we subscribe to the topic,
/// from what we were doing when we subscribed, and never from what is written
/// to the topic: it decides which operations written there we act on. A
/// topic keeps its role for as long as we hold it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopicRole {
    Space(SpaceRole),
    Inbox(InboxRole),
}

impl TopicRole {
    fn from_db(role: i64) -> anyhow::Result<Self> {
        Ok(match role {
            0x00 => Self::Space(SpaceRole::DeviceGroup),
            0x01 => Self::Space(SpaceRole::DirectChat),
            0x02 => Self::Space(SpaceRole::GroupChat),
            0x20 => Self::Inbox(InboxRole::Advertised),
            0x21 => Self::Inbox(InboxRole::Reply),
            0x22 => Self::Inbox(InboxRole::Accepted),
            0x23 => Self::Inbox(InboxRole::Requested),
            other => anyhow::bail!("unknown topic role {other}"),
        })
    }
}

const MIGRATIONS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS identity (
        key TEXT PRIMARY KEY,
        value BLOB NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS topics (
        topic_id BLOB NOT NULL PRIMARY KEY,
        role INTEGER NOT NULL,
        expires_at_nanos INTEGER NULL,
        expected_ack_author BLOB NULL
    )",
    // unfetched_blob_hashes was superseded by mailboxes-manager's
    // mailbox_unfetched_blobs; old dev databases may still carry it.
    "CREATE TABLE IF NOT EXISTS extension_processed_operations (
        hash BLOB PRIMARY KEY,
        topic_id BLOB NOT NULL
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
            let agent_id = AgentId::from(DeviceId::from(private_key.verifying_key()));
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
            sqlx::query_as("SELECT topic_id FROM topics WHERE role <= ?")
                .bind(MAX_SPACE_ROLE)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(id,)| *id).collect())
    }

    /// Whether we subscribed to `topic` as a space rather than a plain stream.
    // TODO: consider newtypes/marker types for topics, moving this into the type system.
    pub async fn is_space(&self, topic: TopicId) -> anyhow::Result<bool> {
        Ok(matches!(
            self.topic_role(topic).await?,
            Some(TopicRole::Space(_))
        ))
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
    ///
    /// The role is written with the row, and the one a space was first
    /// subscribed with stands.
    pub async fn register_space_as_subscribed<K: AutoRegisteredTopic>(
        &self,
        topic: Topic<K>,
        role: SpaceRole,
    ) -> anyhow::Result<()> {
        sqlx::query("INSERT OR IGNORE INTO topics (topic_id, role) VALUES (?, ?)")
            .bind(topic.to_vec())
            .bind(role)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// The role we hold `topic` with, if we hold it.
    pub async fn topic_role(&self, topic: TopicId) -> anyhow::Result<Option<TopicRole>> {
        let row: Option<(i64,)> = sqlx::query_as("SELECT role FROM topics WHERE topic_id = ?")
            .bind(topic.as_bytes().to_vec())
            .fetch_optional(&self.pool)
            .await?;
        row.map(|(role,)| TopicRole::from_db(role)).transpose()
    }

    /// The topic as what the role we hold it with says it is, if we hold it.
    pub async fn held_topic(&self, topic: TopicId) -> anyhow::Result<Option<HeldTopic>> {
        let role = self.topic_role(topic).await?;
        Ok(role.map(|role| HeldTopic::new(topic, role)))
    }

    /// Reads pick a topic's message log by its row (`Node::app_message_log_id`), so
    /// without it the topic's messages are no longer found.
    pub async fn register_topic_as_unsubscribed<K: AutoRegisteredTopic>(
        &self,
        topic: Topic<K>,
    ) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM topics WHERE topic_id = ? AND role <= ?")
            .bind(topic.to_vec())
            .bind(MAX_SPACE_ROLE)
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

    /// Inbox topics this node created and advertises via its QR code.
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
            "SELECT topic_id, expires_at_nanos, expected_ack_author FROM topics WHERE role = ?",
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
            sqlx::query_as("SELECT topic_id, expires_at_nanos FROM topics WHERE role = ?")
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
        self.add_inbox_topic(inbox_topic, InboxRole::Advertised, None)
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
        self.add_inbox_topic(inbox_topic, InboxRole::Accepted, Some(requester))
            .await
    }

    pub async fn add_reply_inbox_topic(
        &self,
        inbox_topic: InboxTopic,
        expected_ack_author: DeviceId,
    ) -> anyhow::Result<()> {
        self.add_inbox_topic(inbox_topic, InboxRole::Reply, Some(expected_ack_author))
            .await
    }

    pub async fn add_requested_inbox_topic(
        &self,
        inbox_topic: InboxTopic,
        inbox_owner: DeviceId,
    ) -> anyhow::Result<()> {
        self.add_inbox_topic(inbox_topic, InboxRole::Requested, Some(inbox_owner))
            .await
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
        sqlx::query("DELETE FROM topics WHERE expected_ack_author = ? AND role = ?")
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
        sqlx::query("DELETE FROM topics WHERE expires_at_nanos < ? AND role = ?")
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
            "SELECT 1 FROM topics WHERE expected_ack_author = ? AND role = ? AND expires_at_nanos >= ?",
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
            "SELECT 1 FROM topics WHERE expected_ack_author = ? AND role = ? AND expires_at_nanos >= ?",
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
            "SELECT expected_ack_author FROM topics WHERE topic_id = ? AND role = ?",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(InboxRole::Reply)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(id,)| id))
    }

    /// Hold `inbox_topic` as an inbox with `role`, or renew it when we
    /// already hold it with that role. Fails on a topic held with another
    /// role: whoever names an inbox to us must not get to change what one of
    /// our topics is for.
    async fn add_inbox_topic(
        &self,
        inbox_topic: InboxTopic,
        role: InboxRole,
        author: Option<DeviceId>,
    ) -> anyhow::Result<()> {
        let nanos = inbox_topic
            .expires_at
            .timestamp_nanos_opt()
            .unwrap_or(0)
            .max(0);
        let written = sqlx::query(
            "INSERT INTO topics (topic_id, expires_at_nanos, role, expected_ack_author)
             VALUES (?, ?, ?, ?)
             ON CONFLICT (topic_id) DO UPDATE SET
                expires_at_nanos = excluded.expires_at_nanos,
                expected_ack_author = excluded.expected_ack_author
             WHERE topics.role = excluded.role",
        )
        .bind(inbox_topic.topic.to_vec())
        .bind(nanos)
        .bind(role)
        .bind(author)
        .execute(&self.pool)
        .await?;
        anyhow::ensure!(
            written.rows_affected() == 1,
            "topic {:?} is already held with another role than {role:?}",
            inbox_topic.topic
        );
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

    /// A requester picks the reply inbox we answer on. One that names a
    /// topic of ours must not change what we hold it for.
    #[tokio::test]
    async fn a_topic_keeps_its_role() {
        let dir = tempfile::tempdir().unwrap();
        let pool = create_sqlite_pool(
            dir.path().join("a_topic_keeps_its_role.db"),
            &sqlite_gate::SqliteGate::default(),
        )
        .await
        .unwrap()
        .pool()
        .clone();
        let store = LocalStore::new(pool).await.unwrap();
        let requester = DeviceId::from(p2panda::SigningKey::from_bytes(&[1; 32]).verifying_key());
        let chat = Topic::<kind::Chat>::new([7; 32]);
        store
            .register_space_as_subscribed(chat, SpaceRole::DirectChat)
            .await
            .unwrap();

        let inbox = InboxTopic {
            expires_at: Utc::now() + Duration::days(1),
            topic: Topic::new([7; 32]),
        };
        assert!(
            store
                .add_accepted_inbox_topic(inbox.clone(), requester)
                .await
                .is_err()
        );
        assert_eq!(
            store.topic_role(*chat).await.unwrap(),
            Some(TopicRole::Space(SpaceRole::DirectChat))
        );

        let advertised = InboxTopic {
            expires_at: inbox.expires_at,
            topic: Topic::new([8; 32]),
        };
        store
            .add_active_inbox_topic(advertised.clone())
            .await
            .unwrap();
        assert!(
            store
                .add_accepted_inbox_topic(advertised.clone(), requester)
                .await
                .is_err()
        );
        store
            .add_active_inbox_topic(advertised.clone())
            .await
            .unwrap();
        assert_eq!(
            store.topic_role(*advertised.topic).await.unwrap(),
            Some(TopicRole::Inbox(InboxRole::Advertised))
        );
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
