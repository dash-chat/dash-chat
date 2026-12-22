mod app_processing;
mod device_group;
mod message_acks;
mod preaccept;
mod profile;
pub(crate) mod publish;
mod report;
pub(crate) mod streams;
mod topic_ops;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use crate::blob_crypto::{BLOB_AUX_INFO, BlobDecryptIndex};
use crate::blob_sync::{BlobFetchConfig, BlobFetchPool, BlobSync, SENTINEL_OP_HASH};
use crate::compat::Capabilities;
use crate::error::{
    AddContactError, AddContactResult, Error, RemoveGroupMemberError, ShutdownError,
};
use crate::filesystem::Filesystem;
use crate::membership::{action_adds_member, membership_action};
use crate::node::streams::{Space, TopicStreams};
#[cfg(feature = "testing")]
use crate::testing::TestNode;
use crate::{ChatRef, HashFnId, OpReference};
use aliased::Aliasing;
use anyhow::{Context, Result};
use chrono::{Duration, Utc};
#[cfg(feature = "testing")]
use dashchat_utils::blob_sync::BlobDownloader;
use dashchat_utils::blob_sync::{BLOB_ENCRYPTION_OVERHEAD, MAX_BLOB_BYTES};
use p2panda::network::MdnsDiscoveryMode;
use p2panda::operation::{Header, LogId, Operation};
use p2panda::{AccessLevel, Hash, NetworkId, Node as P2PandaNode, NodeId, RelayUrl, VerifyingKey};
use p2panda_auth::Access;
use p2panda_auth::group::GroupMember;
use p2panda_auth::group::resolver::StrongRemove;
use p2panda_encryption::crypto::xchacha20::XAeadNonce;
use p2panda_encryption::data_scheme::GroupSecretId;
use p2panda_net::discovery::DiscoveryConfig;
use p2panda_spaces::ActorId;
use p2panda_spaces::SecretsError;
use tokio::sync::{Mutex, mpsc};

use mailbox_client::MailboxesConfig;
use mailboxes_manager::Mailboxes;
use tokio::task::JoinHandle;

use crate::OnlinePeers;
use crate::chat::{
    ChatMessageContent, ChatOp, ChatOpKind, EditCandidate, ReplyCandidate, ValidChatOps,
    collect_deletable_edit_chain, resolve_message_root,
};
use crate::contact::{AddContactQrCode, InboxTopic};
use crate::mailbox::MailboxOperation;
use crate::payload::{ChatPayload, InboxPlaintext, Payload};
use crate::stores::{
    HeldTopic, LocalStore, NodeKeys, OpProjection, OpStore, ReadOperation, ReplyInboxSide,
    SpaceType,
};
use crate::topic::{Topic, TopicId, kind};
use crate::{
    AgentId, AsBody, ChatId, ChatReaction, DeleteCandidate, DeleteMessageError, DeviceGroupId,
    DeviceGroupPayload, DeviceId, EditMessageError, MediaBundle, MediaMetadata, OutgoingFile,
    OutgoingMedia, PendingContactRequest, SealContext, SealError, Sealed, SendMessageError,
};
use crate::{Cbor, NodeBlobSource, Secret};
use dashchat_utils::{NETWORK_ID, RELAY_URL, retry_with_backoff};
use tracing::error;

pub use app_processing::{Notification, OpNotification, SystemNotification};

#[derive(Clone, Debug)]
pub struct NodeConfig {
    pub contact_code_expiry: Duration,
    pub mailboxes_config: MailboxesConfig,
    pub capabilities: Capabilities,
    pub network_id: NetworkId,
    pub mdns_mode: MdnsDiscoveryMode,
    /// Whether to register the node with the hardcoded relay so it is reachable
    /// over the internet.
    pub use_relay: bool,
    /// Whether to participate in peer-to-peer connectivity with other Dash Chat
    /// clients. When disabled, all communication flows through mailbox servers.
    ///
    /// This flag itself gates two of the four p2p surfaces:
    /// - **p2panda random-walk discovery**: when false, zero random walkers run
    ///   (see [`Node::init`]), so the node never gossips its own transport info
    ///   to peers nor learns theirs.
    /// - **p2panda bootstrap nodes**: when false, peers are never registered as
    ///   bootstrap nodes (see `register_bootstrap_node`), so discovery can't
    ///   reach them directly over a relay.
    ///
    /// The other two surfaces are also controlled by sibling fields:
    /// - **mDNS discovery**: [`Self::mdns_mode`].
    /// - **iroh relay** (internet reachability / NAT traversal): [`Self::use_relay`].
    ///
    /// [`Self::no_p2p`] disables all four together.
    /// The Node's initialization will reject any config with `enable_p2p` set to false
    /// and either `mdns_mode` or `use_relay` set to active/true.
    ///
    /// On its own this keeps the iroh endpoint up — mailbox blob/media exchange
    /// rides it. Together with [`Self::enable_blob_sync`] off, nothing needs the
    /// endpoint and the node is spawned with no networking layer at all.
    /// (The blob fetcher does still *attempt* a direct dial to a blob's author
    /// as a fallback source, but with every discovery surface off it has no
    /// address to dial, so those attempts cannot connect.)
    pub enable_p2p: bool,
    /// Whether to open the blob store and run blob sync. When disabled, all
    /// media send/fetch/serve operations error. Independent of [`Self::enable_p2p`]:
    /// `no_p2p` nodes still exchange media blobs through mailboxes over the iroh
    /// endpoint. Only the iOS push extension disables this — it never touches
    /// media, and opening the iroh-blobs `redb` metadata store would deadlock on
    /// the exclusive single-process lock the always-on main app already holds.
    ///
    /// Off together with [`Self::enable_p2p`], it also drops the whole
    /// networking layer: [`Node::iroh_endpoint`] then errors, and every surface
    /// that dials — cloud-mailbox self-registration, the in-process mailbox
    /// server — is unavailable.
    pub enable_blob_sync: bool,
    pub blob_fetch: BlobFetchConfig,
    /// How often the manager's blob sync loop wakes up on its own between
    /// event-driven triggers (publish, connect, network change).
    pub blob_sync_interval: std::time::Duration,
    /// How long the delivery-ack writer waits after new operations arrive
    /// before publishing a [`ChatPayload::MessageAck`], so a burst of incoming
    /// operations is covered by a single ack.
    pub message_ack_debounce: std::time::Duration,
    /// Whether to publish delivery acks at all. Only the iOS push extension
    /// disables this — its short-lived background node must not author
    /// operations.
    pub enable_message_acks: bool,
    /// Whether this node must not author any operations at all. On for the
    /// iOS push extension: it shares the app's store and signs with the app's
    /// key, but an operation it publishes into a topic the app already
    /// follows never passes through the running app's processor — the store
    /// is shared, the streams are not. Side effects that publish are left to
    /// the app, which re-processes the operations this node recorded (see
    /// [`Self::record_processed_operations`]) and performs them itself.
    pub read_only: bool,
    /// A prefix for each topic's stream ack cursor name. When `None`, the node
    /// uses p2panda's default cursor, keyed by the topic.
    pub stream_cursor_prefix: Option<String>,
    /// Whether to defer subscribing to all stored topics and replaying their
    /// backlogs until after `Node::new` returns.
    pub defer_stored_topics_initialization: bool,
    /// Whether to record every operation this node processes that the app has
    /// not acknowledged, for the app to process too. On for the iOS push
    /// extension: whichever process fetches an operation first stores it, and
    /// mailbox fetches and sync only ever ask for what comes after the store's
    /// log heights, so the app is never handed it again. An operation the
    /// extension stored but was killed before recording is handed to it again
    /// by its own replay on its next launch, and recorded then.
    pub record_processed_operations: bool,
    /// Whether to import, on a resync, the operations another node over the
    /// same store recorded as processed. On for the iOS app.
    pub import_recorded_operations: bool,
    /// Every pool the node opens must connect through it, or iOS can suspend
    /// the app in the middle of that pool's writes.
    pub sqlite_gate: sqlite_gate::SqliteGate,
    /// Consulted by the blob push-authorization loop. Created above the node
    /// (and shared with hub spawns) because a hub outlives node rebuilds.
    pub local_hub_registry: dashchat_utils::local_hub::LocalHubRegistry,
}

impl NodeConfig {
    /// Disable p2p features and only use mailbox-based communication.
    pub fn no_p2p(mut self) -> Self {
        self.mdns_mode = MdnsDiscoveryMode::Disabled;
        self.use_relay = false;
        self.enable_p2p = false;
        self
    }

    /// Skip opening the blob store entirely; media operations become unavailable.
    pub fn no_blob_sync(mut self) -> Self {
        self.enable_blob_sync = false;
        self
    }

    #[cfg(feature = "testing")]
    pub fn testing() -> Self {
        use crate::compat::Capabilities;

        let mut mailboxes_config = MailboxesConfig::default();
        mailboxes_config.active_interval = std::time::Duration::from_millis(500);
        mailboxes_config.degraded_interval = std::time::Duration::from_millis(1000);
        mailboxes_config.stopped_interval = std::time::Duration::from_millis(1500);
        mailboxes_config.between_polls_delay = std::time::Duration::from_millis(100);
        Self {
            contact_code_expiry: Duration::days(7),
            mailboxes_config,
            capabilities: Capabilities::current(),
            network_id: *NETWORK_ID,
            // In testing we disable mDNS discovery and do not provide a relay address so as not
            // to effect expected behavior of existing tests.
            mdns_mode: MdnsDiscoveryMode::Disabled,
            use_relay: false,
            enable_p2p: true,
            enable_blob_sync: true,
            // Retry blob downloads quickly so tests don't wait on the
            // production-scale pass interval.
            blob_fetch: BlobFetchConfig {
                concurrency: 4,
                pass_interval: std::time::Duration::from_secs(1),
                attempt_timeout: std::time::Duration::from_secs(3),
                retry_cooldown: std::time::Duration::from_secs(1),
            },
            blob_sync_interval: std::time::Duration::from_secs(1),
            message_ack_debounce: std::time::Duration::from_millis(300),
            enable_message_acks: true,
            read_only: false,
            stream_cursor_prefix: None,
            defer_stored_topics_initialization: false,
            record_processed_operations: false,
            import_recorded_operations: false,
            sqlite_gate: Default::default(),
            local_hub_registry: Default::default(),
        }
    }

    #[cfg(feature = "testing")]
    pub fn random_network_id(mut self) -> Self {
        self.network_id = p2panda::Topic::random().into();
        self
    }
}

impl Default for NodeConfig {
    fn default() -> Self {
        Self {
            contact_code_expiry: Duration::days(7),
            mailboxes_config: MailboxesConfig::default(),
            capabilities: Capabilities::current(),
            network_id: *NETWORK_ID,
            mdns_mode: MdnsDiscoveryMode::Active,
            use_relay: true,
            enable_p2p: true,
            enable_blob_sync: true,
            blob_fetch: BlobFetchConfig::default(),
            blob_sync_interval: std::time::Duration::from_secs(4),
            message_ack_debounce: std::time::Duration::from_millis(300),
            enable_message_acks: true,
            read_only: false,
            stream_cursor_prefix: None,
            defer_stored_topics_initialization: false,
            record_processed_operations: false,
            import_recorded_operations: false,
            sqlite_gate: Default::default(),
            local_hub_registry: Default::default(),
        }
    }
}

pub struct NodeStorageInputs {
    pub filesystem: Filesystem,
    pub db_pool: sqlite_gate::GatedPool,
    pub local_store: LocalStore,
}

pub type DashResolver = StrongRemove<VerifyingKey, Hash, Operation, ()>;

#[derive(Clone)]
pub struct Node {
    pub op_store: OpStore,

    pub mailboxes: Mailboxes<MailboxOperation, OpStore>,

    pub online_peers: OnlinePeers,

    pub config: NodeConfig,

    notification_tx: Option<mpsc::Sender<Notification>>,
    topic_subscribed_tx: Option<mpsc::Sender<TopicId>>,

    streams: Arc<TopicStreams>,
    processor_cancel_tx: mpsc::Sender<()>,
    processor_handle: Arc<Mutex<Option<JoinHandle<()>>>>,
    stored_topics_init_handle: Arc<Mutex<Option<JoinHandle<()>>>>,

    /// All bootstrap nodes we have registered on our node.
    ///
    /// These are kept to avoid redundant duplicate calls to node.insert_bootstrap.
    registered_bootstraps: Arc<Mutex<HashSet<(NodeId, RelayUrl)>>>,

    pub local_store: LocalStore,
    pub projection: OpProjection,
    /// Held only so the gate keeps watching these pools for as long as the node lives.
    _local_pool: sqlite_gate::GatedPool,
    _op_store_pool: sqlite_gate::GatedPool,
    http_client: Arc<dashchat_utils::HttpClient>,
    node_keys: NodeKeys,

    filesystem: Filesystem,
    /// `None` when [`NodeConfig::enable_blob_sync`] is off (the iOS push
    /// extension), which only reads the operation to build a notification and
    /// never touches media blobs. Skipping it avoids opening the iroh-blobs
    /// `redb` metadata store — whose exclusive single-process lock the always-on
    /// main app holds, which would otherwise deadlock the extension's node build.
    blob_sync: Option<BlobSync>,
    blob_decrypt_index: BlobDecryptIndex,
    blob_fetch_handle: Arc<Mutex<Option<JoinHandle<()>>>>,
    /// `None` when p2panda was spawned with no networking layer, which happens
    /// once nothing needs the endpoint (see [`Self::init`]).
    endpoint: Option<p2panda::Endpoint>,
    network_change_handle: Arc<Mutex<Option<JoinHandle<()>>>>,
    message_ack_trigger: Arc<tokio::sync::Notify>,
    message_ack_handle: Arc<Mutex<Option<JoinHandle<()>>>>,

    // Items largely to do with creation of direct chat space
    contact_acceptance: Arc<Mutex<()>>,
    preaccept_replay: Arc<Mutex<()>>,
    accept_completion: Arc<Mutex<()>>,
    profile_push: Arc<Mutex<()>>,

    device_group_topic: DeviceGroupId,
    dirty_ack_topics: Arc<std::sync::Mutex<HashSet<ChatId>>>,
}

/// How long a send waits for the chat space's encryption secrets to become established
/// before failing.
const BLOB_ENCRYPT_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Refuse to publish an encrypted media item larger than [`MAX_BLOB_BYTES`] so an honest
/// node never references a blob that the fetcher's own cap would reject.
fn ensure_blob_size(size: u64, _name: &str) -> anyhow::Result<()> {
    if size + BLOB_ENCRYPTION_OVERHEAD > MAX_BLOB_BYTES {
        anyhow::bail!("a media item is {size} bytes, exceeds {MAX_BLOB_BYTES} byte limit");
    }
    Ok(())
}

impl Node {
    pub async fn new(
        data_path: PathBuf,
        config: NodeConfig,
        notification_tx: Option<mpsc::Sender<Notification>>,
        topic_subscribed_tx: Option<mpsc::Sender<TopicId>>,
    ) -> Result<Self> {
        let filesystem = Filesystem::new(data_path);
        let db_pool =
            crate::stores::create_sqlite_pool(filesystem.local_store_path(), &config.sqlite_gate)
                .await?;
        let local_store = LocalStore::new(db_pool.pool().clone()).await?;
        let projection = OpProjection::new(db_pool.pool().clone()).await?;
        let node_keys = local_store.node_keys().await?;

        let storage = NodeStorageInputs {
            filesystem,
            db_pool,
            local_store,
        };

        Self::init(
            storage,
            projection,
            node_keys,
            config,
            notification_tx,
            topic_subscribed_tx,
        )
        .await
    }

    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?node_keys.device_id().aliased())))]
    pub async fn init(
        storage: NodeStorageInputs,
        projection: OpProjection,
        node_keys: NodeKeys,
        config: NodeConfig,
        notification_tx: Option<mpsc::Sender<Notification>>,
        topic_subscribed_tx: Option<mpsc::Sender<TopicId>>,
    ) -> Result<Self> {
        // A no-p2p config must fully disable p2p: `enable_p2p == false` is only
        // coherent when mDNS is disabled and no relay is used. Reject a config
        // that contradicts itself rather than silently leaving a p2p surface on.
        if !config.enable_p2p
            && (!matches!(config.mdns_mode, MdnsDiscoveryMode::Disabled) || config.use_relay)
        {
            anyhow::bail!(
                "invalid NodeConfig: enable_p2p is false but a p2p surface is still on \
                 (mdns_mode = {:?}, use_relay = {})",
                config.mdns_mode,
                config.use_relay,
            );
        }

        // === p2panda node === //

        let url = format!(
            "sqlite://{}",
            storage.filesystem.op_store_path().to_string_lossy()
        );
        // Nothing needs the iroh endpoint once p2p and blob sync are both off, so
        // p2panda is spawned with no networking layer at all. `no_p2p` alone is not
        // enough: mailbox media exchange dials the mailbox over iroh.
        let no_networking = !config.enable_p2p && !config.enable_blob_sync;

        let op_store_pool = crate::stores::create_op_store_pool(&url, &config.sqlite_gate).await?;
        let mut builder = P2PandaNode::builder()
            .network_id(config.network_id)
            .credentials(node_keys.credentials())
            .database_pool(op_store_pool.pool().clone())
            // Acknowledge operations explicitly, only once application-layer
            // processing has finished (see `spawn_application_processor_task`).
            .ack_policy(p2panda::node::AckPolicy::Explicit);

        if no_networking {
            builder = builder.offline();
        } else {
            builder = builder.mdns_mode(config.mdns_mode.clone());

            if config.use_relay {
                builder = builder.relay_url(RELAY_URL.clone());
            }

            // Phones change network under a running node; the connections from before
            // the change must die quickly so peers stop being dialled at the old address.
            #[cfg(any(target_os = "android", target_os = "ios"))]
            {
                builder = builder
                    .keep_alive_interval(std::time::Duration::from_secs(1))
                    .max_idle_timeout(std::time::Duration::from_secs(3));
            }

            if !config.enable_p2p {
                builder = builder.discovery_config(DiscoveryConfig {
                    random_walkers_count: 0,
                    ..Default::default()
                });
            }
        }

        let p2panda_node = builder.spawn().await?;
        // @TODO: the store() method is behind the "test_utils" feature flag, if we actually do
        // need access to the store then we should make this method public.
        let store = p2panda_node.store();
        let endpoint = match no_networking {
            true => None,
            false => Some(p2panda_node.endpoint()?),
        };

        let (streams, drain) = TopicStreams::new(p2panda_node, config.stream_cursor_prefix.clone());
        let streams = Arc::new(streams);

        let device_group_topic = match storage.local_store.device_group_topic().await? {
            Some(topic) => topic,
            None => {
                // A read-only node (the push extension) leaves creating it to the app.
                anyhow::ensure!(
                    !config.read_only,
                    "a read-only node cannot start before the device group exists"
                );
                let (topic, _) = streams.create_space().await?;
                storage.local_store.set_device_group_topic(topic).await?
            }
        };

        // === stores === //

        // @TODO: I didn't look too closely into if these stores are needed yet. It's possible we
        // can reduce the need for these wrappers by either moving generally useful methods into
        // p2panda or finding alternative routes to achieve the same queries.
        let op_store = OpStore::from_sqlite(store.clone(), streams.clone());

        // === mailboxes === //

        let mailboxes = Mailboxes::spawn_with_db(
            storage.filesystem.mailbox_sync_tracker_path(),
            &config.sqlite_gate,
            op_store.clone(),
            config.mailboxes_config.clone(),
        )
        .await?;

        // === blob sync === //

        // The push extension never touches media and must not open the
        // iroh-blobs store — its `redb` metadata db takes an exclusive
        // single-process lock the always-on main app already holds, which would
        // deadlock this build. It reads the operation and builds a notification
        // from its payload only, so blob sync is skipped entirely.
        let blob_decrypt_index = BlobDecryptIndex::default();
        let blob_sync = if config.enable_blob_sync {
            let endpoint = endpoint
                .clone()
                .context("blob sync needs an iroh endpoint")?;
            let self_endpoint = iroh::EndpointId::from_bytes(node_keys.device_id().as_bytes())?;
            let source_lookup = crate::blob_sync::MixedSourceLookup::new(
                op_store.clone(),
                mailboxes.clone(),
                self_endpoint,
            );

            // LogId = blake3(topic.as_bytes()) is one-way and the op-store does not
            // persist TopicId alongside each operation, so we invert it by hashing
            // the topics we subscribe to (chat media lives in subscribed chat
            // topics). Without this the pool starts empty and a blob left
            // undownloaded at shutdown is never re-queued — only the live path adds
            // it — so it can never load again after a restart.
            let blob_fetch = BlobFetchPool::from_ops(
                op_store.get_all_operations_not_fully_sorted(),
                op_store.store.clone(),
                &blob_decrypt_index,
            )
            .await?;
            Some(
                BlobSync::new(
                    endpoint,
                    storage.filesystem.blobs_store_path(),
                    blob_fetch,
                    source_lookup,
                    mailboxes.blob_tracker().clone(),
                    config.local_hub_registry.clone(),
                )
                .await?,
            )
        } else {
            None
        };

        // === node === //

        let (processor_cancel_tx, processor_cancel_rx) = mpsc::channel(1);
        let online_peers =
            OnlinePeers::new(node_keys.device_id(), projection.clone(), streams.clone());
        let node = Self {
            online_peers,
            op_store,
            mailboxes,
            config,
            filesystem: storage.filesystem,
            local_store: storage.local_store,
            projection,
            _local_pool: storage.db_pool,
            _op_store_pool: op_store_pool,
            http_client: Arc::new(dashchat_utils::http_client()?),
            node_keys,
            notification_tx,
            topic_subscribed_tx,
            streams,
            processor_cancel_tx,
            processor_handle: Default::default(),
            stored_topics_init_handle: Default::default(),
            registered_bootstraps: Default::default(),
            blob_sync,
            blob_decrypt_index,
            blob_fetch_handle: Default::default(),
            endpoint,
            network_change_handle: Default::default(),
            message_ack_trigger: Default::default(),
            message_ack_handle: Default::default(),
            contact_acceptance: Default::default(),
            preaccept_replay: Default::default(),
            accept_completion: Default::default(),
            profile_push: Default::default(),
            device_group_topic,
            dirty_ack_topics: Default::default(),
        };

        // === application processor task === //

        let processor_handle = node.spawn_application_processor_task(drain, processor_cancel_rx);
        node.processor_handle.lock().await.replace(processor_handle);

        // === blob fetch loop === //

        if let Some(blob_sync) = &node.blob_sync {
            let blob_fetch_handle = blob_sync.spawn_fetch_loop(node.config.blob_fetch.clone());
            node.blob_fetch_handle
                .lock()
                .await
                .replace(blob_fetch_handle);
        }

        // === network change notifier === //

        let network_change_handle =
            crate::network_change_notifier::spawn(node.endpoint.clone(), node.mailboxes.clone());
        node.network_change_handle
            .lock()
            .await
            .replace(network_change_handle);

        // === blob sync loop === //

        // The push extension has no blob store (`enable_blob_sync = false`).
        // Starting the sync there would poison the mailboxes'
        // `mailbox_blob_sync_state` table — shared with the main app over the
        // same filesystem path — by advancing every log's blob height past
        // its op watermark without ever announcing a blob.
        if node.blob_sync.is_some() {
            node.mailboxes.start_blob_sync(
                NodeBlobSource::new(node.clone()),
                node.blob_reader(),
                node.config.blob_sync_interval,
            );
        }

        // === topics, then message ack writer === //

        // The ack writer's startup reconciliation publishes into stored chat
        // spaces, so it must start only after those spaces are rejoined.
        if node.config.defer_stored_topics_initialization {
            // Initialize stored topics on a background task so the node is
            // returned immediately. This keeps app launch responsive while still ensuring all
            // topics are eventually subscribed. Retry with backoff so transient
            // SQLite or mailbox failures do not leave topics unsubscribed.
            // The handle is aborted during shutdown so teardown does not race
            // the replay.
            let init_handle = tokio::spawn({
                let node = node.clone();
                async move {
                    let _ = retry_with_backoff(
                        None,
                        std::time::Duration::from_secs(1),
                        std::time::Duration::from_secs(60),
                        "initialize_stored_topics",
                        || async { node.initialize_stored_topics().await },
                    )
                    .await;
                    node.spawn_message_ack_writer().await;
                }
            });
            node.stored_topics_init_handle
                .lock()
                .await
                .replace(init_handle);
        } else {
            node.initialize_stored_topics().await?;
            node.spawn_message_ack_writer().await;
        }

        Ok(node)
    }

    async fn spawn_message_ack_writer(&self) {
        if !self.config.enable_message_acks {
            return;
        }
        let ack_handle = message_acks::spawn_message_ack_task(
            self.clone(),
            self.config.message_ack_debounce,
            self.message_ack_trigger.clone(),
        );
        self.message_ack_handle.lock().await.replace(ack_handle);
    }

    pub fn data_path(&self) -> &PathBuf {
        self.filesystem.data_path()
    }

    pub async fn get_active_inbox_topics(&self) -> Result<BTreeSet<InboxTopic>, Error> {
        self.local_store
            .get_advertised_inbox_topics()
            .await
            .map_err(|err| Error::GetActiveInboxes(format!("{err}")))
    }

    /// Create a new contact QR code with configured expiry time,
    /// subscribe to the inbox topic for it, and register the topic as active.
    pub async fn create_add_contact_qr_code(&self) -> Result<AddContactQrCode, crate::Error> {
        let (inbox_topic, nonce) = InboxTopic::new_random(
            &self.device_id(),
            Utc::now() + self.config.contact_code_expiry,
        );
        self.local_store
            .add_active_inbox_topic(inbox_topic.clone())
            .await
            .map_err(|err| crate::Error::AddActiveInbox(format!("{err}")))?;
        self.initialize_stream(*inbox_topic.topic)
            .await
            .map_err(|err| crate::Error::InitializeTopic(format!("{err}")))?;

        let profile_name = self
            .my_profile()
            .await
            .ok()
            .flatten()
            .map(|profile| profile.full_name())
            .unwrap_or_default();

        Ok(AddContactQrCode::new(self.device_id(), nonce, profile_name))
    }

    pub fn agent_id(&self) -> AgentId {
        self.node_keys.agent_id
    }

    pub fn device_id(&self) -> DeviceId {
        self.node_keys.device_id()
    }

    /// Encrypt an inbox message this device publishes on `topic`, so that
    /// only we and `recipient` can read it.
    fn sealed_payload<T: Cbor>(
        &self,
        topic: Topic<kind::Inbox>,
        recipient: DeviceId,
        plaintext: &T,
    ) -> Result<Sealed<T>, SealError> {
        let context = SealContext {
            topic: topic.into(),
            sender: self.device_id(),
            recipient,
        };
        Sealed::seal(plaintext, &self.node_keys.private_key, &context)
    }

    /// Decrypt an inbox message that `author` published on `topic`: one
    /// addressed to this device, or one of our own. Fails for every other
    /// message.
    pub fn open_sealed_payload<T: Cbor>(
        &self,
        topic: TopicId,
        author: DeviceId,
        payload: &Sealed<T>,
    ) -> Result<T, SealError> {
        payload.open(&self.node_keys.private_key, topic, author)
    }

    /// The other party of an inbox message `author` published on `topic`,
    /// when we are its sender or its recipient.
    pub(crate) fn sealed_peer<T: Cbor>(
        &self,
        topic: TopicId,
        author: DeviceId,
        payload: &Sealed<T>,
    ) -> anyhow::Result<DeviceId> {
        if author != self.device_id() {
            return Ok(author);
        }
        Ok(payload.recipient(&self.node_keys.private_key, topic, author)?)
    }

    /// An inbox message as the frontend reads it, if this device can open it.
    pub fn readable_inbox_message(
        &self,
        topic: TopicId,
        author: DeviceId,
        sealed: &Sealed<InboxPlaintext>,
    ) -> Option<serde_json::Value> {
        let plaintext = self.open_sealed_payload(topic, author, sealed).ok()?;
        serde_json::to_value(&plaintext).ok()
    }

    /// The inbox message a notification carries, when it is addressed to
    /// this device.
    pub fn inbox_message(&self, notification: &OpNotification) -> Option<InboxPlaintext> {
        let Some(Payload::Inbox(sealed)) = &notification.payload else {
            return None;
        };
        let author = DeviceId::from(notification.header.verifying_key);
        self.open_sealed_payload(notification.topic, author, sealed)
            .ok()
    }

    pub fn blob_sync_optional(&self) -> Option<&crate::blob_sync::BlobSync> {
        self.blob_sync.as_ref()
    }

    #[cfg(feature = "testing")]
    pub fn blob_sync(&self) -> &crate::blob_sync::BlobSync {
        self.blob_sync
            .as_ref()
            .expect("blob sync is enabled for p2p (testing) nodes")
    }

    /// The blob delivery tracker, owned by the mailboxes manager: what each
    /// mailbox still lacks, persisted in the manager's database.
    pub fn unfetched_blob_tracker(
        &self,
    ) -> std::sync::Arc<dyn mailbox_client::UnfetchedBlobTracker> {
        self.mailboxes.blob_tracker().clone()
    }

    pub fn http_client(&self) -> Arc<dashchat_utils::HttpClient> {
        self.http_client.clone()
    }

    /// A blob-bytes source backed by this node's blob store, for the toy mailbox
    /// client to upload blob bytes inline. Reads error when blob sync is disabled
    /// (e.g. the push extension), which makes the client fall back to announcing
    /// hashes only.
    pub fn blob_reader(&self) -> std::sync::Arc<dyn mailbox_client::BlobReader> {
        std::sync::Arc::new(NodeBlobReader {
            blob_sync: self.blob_sync.clone(),
        })
    }

    /// A pusher backed by this node's iroh endpoint and blob store, for the toy
    /// mailbox client to push blobs to a mailbox over iroh. `None` when the node
    /// has no networking layer or blob sync is disabled.
    pub async fn blob_pusher(&self) -> Option<mailbox_client::IrohPusher> {
        if self.endpoint.is_none() {
            return None;
        }
        let blob_sync = self.blob_sync.clone()?;
        let endpoint = match self.iroh_endpoint().await {
            Ok(endpoint) => endpoint,
            Err(err) => {
                // A networked node whose endpoint can't be read is a real
                // degradation: without a pusher the client silently runs on
                // the HTTP fallback alone.
                tracing::warn!(?err, "blob pusher unavailable");
                return None;
            }
        };
        let alpn =
            p2panda_net::hash_protocol_id_with_network_id(iroh_blobs::ALPN, self.config.network_id);
        Some(mailbox_client::IrohPusher::new(
            endpoint,
            blob_sync.blobs.store().clone(),
            alpn,
        ))
    }

    /// Tell the manager the set of things-that-might-be-owed-to-mailboxes has
    /// changed (e.g. a publish just landed a new blob), so it should run a
    /// sync pass now rather than wait out the next interval. Pure wake-up.
    pub fn notify_blobs_changed(&self) {
        self.mailboxes.notify_blobs_changed();
    }

    /// Catch up after the process was suspended as after a network change: a
    /// suspended process misses network changes, and iOS may close its sockets.
    pub async fn resume(&self) {
        crate::network_change_notifier::handle_network_change(
            self.endpoint.as_ref(),
            &self.mailboxes,
        )
        .await;
    }

    /// Use the node's device ID as an iroh endpoint id.
    ///
    /// This is equivalent to `self.iroh_endpoint().await.unwrap().id()`,
    /// but avoids the async call.
    ///
    /// PANICS if the device ID is not a valid verifying key.
    pub fn endpoint_id(&self) -> iroh::EndpointId {
        iroh::EndpointId::from_bytes(self.device_id().as_bytes())
            .expect("device id is a valid endpoint id")
    }

    /// The underlying iroh endpoint. An in-process mailbox shares this so its
    /// `/health` response advertises the node's dialing address. Errors on a
    /// node spawned with no networking layer.
    pub async fn iroh_endpoint(&self) -> Result<iroh::Endpoint> {
        let endpoint = self
            .endpoint
            .as_ref()
            .context("this node has no networking layer and so no iroh endpoint")?;
        Ok(endpoint.endpoint().await?)
    }

    /// Add (or refresh) a peer's dialing address (relay + direct addresses) in
    /// the p2panda address book so the iroh blob downloader can reach that peer
    /// by its EndpointId. Used for mailbox `/health` self-addresses and for peer
    /// addresses forwarded by a user's opt-in local mailbox. Always overwrites
    /// any existing entry so a stale one (refused by `AddressBookDiscovery`) is
    /// refreshed and becomes dialable again.
    pub async fn insert_peer_addr(&self, addr: iroh::EndpointAddr) -> Result<()> {
        // A node with no networking layer dials nobody, so it keeps no address
        // book. Callers register a mailbox's address on every poll; erroring
        // here would take the mailbox registration down with it.
        if self.endpoint.is_none() {
            tracing::debug!(
                peer = %addr.id,
                "skipping peer address: this node has no networking layer"
            );
            return Ok(());
        }
        // Our own address is not a peer's: kept as one, it would replace the one
        // this node signs.
        if addr.id == self.endpoint_id() {
            return Ok(());
        }

        self.streams.register_peer_addr(addr).await?;
        Ok(())
    }

    /// The node's blob sync, or an error when blob sync is disabled (the push
    /// extension never opens a blob store). Only the media send/serve paths —
    /// never reached by the extension — call this.
    fn require_blob_sync(&self) -> Result<&BlobSync> {
        self.blob_sync
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("media blob operations require blob sync enabled"))
    }

    #[cfg(feature = "testing")]
    /// The node's iroh-blobs protocol handle, sharing its blob store. An
    /// in-process mailbox uses this so relayed blobs land in—and are served
    /// from—the same store on the same endpoint as the node.
    pub fn blobs(&self) -> iroh_blobs::BlobsProtocol {
        self.blob_sync
            .as_ref()
            .expect("blob sync is enabled for p2p (testing) nodes")
            .blobs
            .clone()
    }

    #[cfg(feature = "testing")]
    /// The node's blob downloader, for an in-process mailbox to fetch blobs
    /// into the shared blob store over the node's endpoint.
    pub fn blob_downloader(&self) -> Arc<dyn BlobDownloader> {
        self.blob_sync
            .as_ref()
            .expect("blob sync is enabled for p2p (testing) nodes")
            .downloader()
    }

    #[cfg(feature = "testing")]
    /// Topics the blob fetch pool currently associates with `hash`. Lets a test
    /// assert that startup hydration re-queued a stored op's blob.
    pub async fn blob_fetch_pool_topics_for(&self, hash: iroh_blobs::Hash) -> Vec<TopicId> {
        self.blob_sync
            .as_ref()
            .expect("blob sync is enabled for p2p (testing) nodes")
            .fetch_pool
            .topics_for(hash)
            .await
    }

    pub fn device_group_topic(&self) -> DeviceGroupId {
        self.device_group_topic
    }

    /// The id of our direct chat with `peer`, once a contact request from
    /// either of us has been processed.
    ///
    /// Once the request is accepted, this is the space the chat takes place
    /// in. Before that no space exists, and this is the id both of us derive
    /// for the pending chat.
    pub async fn direct_chat_id(&self, peer: DeviceId) -> anyhow::Result<Option<ChatId>> {
        if let Some(space) = self.projection.accepted_direct_chat(peer).await? {
            return Ok(Some(space));
        }
        let requested = self.projection.has_contact_request_with(peer).await?;
        Ok(requested.then(|| crate::pending_direct_chat_id(self.device_id(), peer)))
    }

    /// The id `chat` goes by now: a direct chat that was opened under the id
    /// of its contact request goes by its space once the request is accepted.
    pub async fn current_chat_id(&self, chat: ChatId) -> anyhow::Result<ChatId> {
        self.projection.current_chat_id(chat).await
    }

    /// The id the operations of the chat that `chat` names live under now.
    pub async fn chat_id_of(&self, chat: ChatRef) -> anyhow::Result<ChatId> {
        self.projection.chat_id_of_ref(self.device_id(), chat).await
    }

    /// Whether `chat` is a direct chat whose contact request is not accepted
    /// yet, so that its operations will move to a space.
    pub async fn direct_chat_is_pending(&self, chat: ChatRef) -> anyhow::Result<bool> {
        match chat {
            ChatRef::Direct(peer) => {
                Ok(self.projection.accepted_direct_chat(peer).await?.is_none())
            }
            ChatRef::Group(_) => Ok(false),
        }
    }

    /// How the chat at `topic` is named for as long as it exists: a direct
    /// chat by the device it is with, anything else by `topic` itself.
    pub async fn chat_ref(&self, topic: TopicId) -> anyhow::Result<ChatRef> {
        self.projection.chat_ref(ChatId::from_topic_id(topic)).await
    }

    /// The space of our direct chat with `peer`, which exists once the contact
    /// request between us was accepted.
    pub async fn accepted_direct_chat(&self, peer: DeviceId) -> anyhow::Result<Option<ChatId>> {
        self.projection.accepted_direct_chat(peer).await
    }

    #[cfg(feature = "testing")]
    pub async fn direct_chat_with(&self, other: &TestNode) -> ChatId {
        self.direct_chat_id(other.device_id())
            .await
            .unwrap()
            .expect("no contact request was exchanged with this node")
    }

    /// [`Self::direct_chat_id`] of someone we exchanged a contact request with.
    pub(crate) async fn known_direct_chat_id(&self, peer: DeviceId) -> anyhow::Result<ChatId> {
        self.direct_chat_id(peer)
            .await?
            .ok_or_else(|| anyhow::anyhow!("no direct chat with {:?}", peer.aliased()))
    }

    /// Create the space of our direct chat with `peer`, whose contact request
    /// we are accepting, with the two of us in it as equals.
    async fn create_direct_chat_space(&self, peer: DeviceId) -> anyhow::Result<ChatId> {
        self.keybundle_of(peer).await?;
        let (chat_id, _) = self.create_space(SpaceType::DirectChat, vec![]).await?;
        let space = self.streams.space(chat_id.into()).await?;
        self.add_member_to_space(&space, *peer, AccessLevel::Write)
            .await?;
        // TODO(ACID): Ensure the self-demotion happens ASAP if interrupted.
        let myself = *self.device_id();
        space
            .run(async move |s| s.demote(myself, AccessLevel::Write).await)
            .await??;
        self.publish_my_profile_to(chat_id).await?;
        tracing::info!(chat_id = ?chat_id.aliased(), "created direct chat space");
        Ok(chat_id)
    }

    /// When each of us two requested the other, only one of us answers, so
    /// that only one space gets created. This is whether that one is us.
    ///
    /// The two requests accept nothing by themselves. The one who answers
    /// accepts the other's request like a tap on accept would, as soon as it
    /// holds both requests. The chat is accepted on each side once the
    /// `ContactRequestAccept` that comes of it is processed there, and the
    /// request of the one who answered is never answered.
    pub(crate) fn answers_crossed_requests_with(&self, peer: DeviceId) -> bool {
        self.device_id() < peer
    }

    /// Accept the contact request of `peer` in the background, if it crossed
    /// ours, we are the one of the two who answers, and we have not yet.
    pub(crate) async fn answer_crossed_requests_with(&self, peer: DeviceId) -> anyhow::Result<()> {
        let crossed = self
            .projection
            .requests_crossed(self.device_id(), peer)
            .await?;
        if !crossed
            || self.config.read_only
            || !self.answers_crossed_requests_with(peer)
            || self.is_accepted_contact(peer).await?
        {
            return Ok(());
        }
        if let Some(agent_id) = self.lookup_contact(peer).await? {
            self.spawn_crossed_request_accept(agent_id);
        }
        Ok(())
    }

    /// Accept the contact request of `peer` in the background, as the answer
    /// to two requests that crossed.
    pub(crate) fn spawn_crossed_request_accept(&self, peer_agent_id: AgentId) {
        let node = self.clone();
        tokio::spawn(async move {
            if let Err(err) = node.accept_contact(peer_agent_id).await {
                tracing::warn!(?err, "failed to auto-accept mutual contact request");
            }
        });
    }

    pub async fn create_chat_group(
        &self,
        mut initial_members: BTreeMap<VerifyingKey, p2panda_auth::Access>,
    ) -> anyhow::Result<ChatId> {
        let device_ids: Vec<DeviceId> = initial_members
            .keys()
            .map(|verifying_key| DeviceId::from(*verifying_key))
            .collect();

        let contacts = self.projection.lookup_contacts(&device_ids).await?;
        let device_to_agent: BTreeMap<DeviceId, AgentId> = device_ids
            .iter()
            .filter_map(|did| match contacts.get(did) {
                Some(agent) => Some((*did, *agent)),
                None => {
                    tracing::warn!(
                        "Contact not found (when creating group): {:?}",
                        did.aliased()
                    );
                    None
                }
            })
            .collect();
        // The creator must always have Manage access
        initial_members.insert(*self.device_id(), p2panda_auth::Access::manage());

        let initial_members: Vec<_> = initial_members
            .into_iter()
            .map(|(verifying_key, access)| (GroupMember::Individual(verifying_key), access))
            .collect();

        let (chat_id, added) = self
            .create_space(SpaceType::GroupChat, initial_members)
            .await?;
        tracing::info!(
            me = ?self.device_id().aliased(),
            chat_id = ?chat_id.aliased(),
            member_count = added.len(),
            "created group"
        );
        self.publish_my_profile_to(chat_id).await?;

        // Ensure that future non-contact members can see every initial member's
        // profile, including the creator's. The creator is the only node that
        // knows all of these agent_ids (initial members are by definition the
        // creator's contacts), so we publish them here.
        let mut introduced_agents = device_to_agent.clone();
        introduced_agents.insert(self.device_id(), self.agent_id());
        self.introduce_agents_to_group(chat_id, introduced_agents)
            .await?;

        for (device_id, agent) in &device_to_agent {
            let add = added.get(device_id).copied().ok_or_else(|| {
                anyhow::anyhow!("no operation added {:?} to the group", device_id.aliased())
            })?;
            self.invite_to_group(chat_id, *agent, add).await?;
        }
        Ok(chat_id)
    }

    /// Create a space with the given members, returning its id and, for each member other
    /// than us, the hash of the operation that admits it.
    async fn create_space(
        &self,
        space_type: SpaceType,
        initial_members: Vec<(GroupMember<VerifyingKey>, Access)>,
    ) -> anyhow::Result<(ChatId, BTreeMap<DeviceId, Hash>)> {
        // Boxed: p2panda's space futures are large enough to overflow the stack when
        // inlined into every caller up the chain.
        Box::pin(self.create_space_unboxed(space_type, initial_members)).await
    }

    async fn create_space_unboxed(
        &self,
        space_type: SpaceType,
        initial_members: Vec<(GroupMember<VerifyingKey>, Access)>,
    ) -> anyhow::Result<(ChatId, BTreeMap<DeviceId, Hash>)> {
        let (chat_id, space) = self.create_and_register_space(space_type).await?;
        let added = self
            .add_initial_members(chat_id, &space, initial_members)
            .await?;
        Ok((chat_id, added))
    }

    /// Publish a Create for a space at a chosen id, bypassing the usual checks, to
    /// probe what p2panda does when a space id already has a Create root elsewhere.
    #[cfg(feature = "testing")]
    pub async fn create_space_at(
        &self,
        chat_id: ChatId,
        space_type: SpaceType,
        initial_members: Vec<(GroupMember<VerifyingKey>, Access)>,
    ) -> anyhow::Result<()> {
        let (chat_id, space) =
            Box::pin(self.create_and_register_space_at(chat_id, space_type)).await?;
        Box::pin(self.add_initial_members(chat_id, &space, initial_members)).await?;
        Ok(())
    }

    async fn add_initial_members(
        &self,
        chat_id: ChatId,
        space: &Space,
        initial_members: Vec<(GroupMember<VerifyingKey>, Access)>,
    ) -> anyhow::Result<BTreeMap<DeviceId, Hash>> {
        let mut added = BTreeMap::new();
        for (member, access) in initial_members {
            if member.id() == *self.device_id() {
                continue;
            }
            // TODO: this erases info about Individual vs Group member.
            // Do we need a proper Group in the Space to account for this?
            let add = self
                .add_member_to_space(space, member.id(), access.level)
                .await?;
            added.insert(DeviceId::from(member.id()), add);
        }
        self.join_presence(chat_id).await?;
        Ok(added)
    }

    /// Add a member to a space, returning the hash of the group-auth operation that admits it.
    async fn add_member_to_space(
        &self,
        space: &Space,
        member: VerifyingKey,
        access: AccessLevel,
    ) -> anyhow::Result<Hash> {
        let hashes = space
            .run(async move |space| space.add(member, access).await)
            .await??;
        for hash in hashes {
            let Some(operation) = self.op_store.get_operation(&hash).await? else {
                continue;
            };
            let adds_member = membership_action(&operation.header)
                .is_some_and(|action| action_adds_member(&action, DeviceId::from(member)));
            if adds_member {
                return Ok(hash);
            }
        }
        Err(anyhow::anyhow!(
            "adding {:?} to the space published no operation admitting it",
            DeviceId::from(member).aliased()
        ))
    }

    /// This is a temporary hack until we have device groups, see docs for [`ChatPayload::IntroduceAgents`].
    async fn introduce_agents_to_group(
        &self,
        chat_id: ChatId,
        agents: BTreeMap<DeviceId, AgentId>,
    ) -> anyhow::Result<()> {
        self.publish(
            chat_id,
            Payload::Chat(ChatPayload::IntroduceAgents { agents }),
            Some(&format!("introduce_to_group({:?})", chat_id.aliased())),
        )
        .await?;
        Ok(())
    }

    async fn invite_to_group(
        &self,
        chat_id: ChatId,
        person: AgentId,
        add_member_operation_hash: Hash,
    ) -> anyhow::Result<()> {
        let payload = Payload::Chat(ChatPayload::JoinGroup {
            chat_id,
            add_member_operation_hash,
        });
        tracing::info!(
            "{:?} is inviting {:?} to group {:?}",
            self.device_id().aliased(),
            person.aliased(),
            chat_id.aliased(),
        );
        let device_id = self
            .projection
            .lookup_contact_by_agent_id(person)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Contact not found in lookup table"))?;
        let direct_chat_id = self.known_direct_chat_id(device_id).await?;
        self.publish(
            direct_chat_id,
            payload,
            Some(&format!(
                "invite_to_group({:?}, {:?})",
                chat_id.aliased(),
                device_id.aliased()
            )),
        )
        .await?;
        Ok(())
    }

    async fn add_group_member_to_space(
        &self,
        chat_id: ChatId,
        member: VerifyingKey,
        access: p2panda_auth::Access,
    ) -> anyhow::Result<Hash> {
        let space = self.streams.space(chat_id.into()).await?;
        self.add_member_to_space(&space, member, access.level).await
    }

    async fn remove_group_member_from_space(
        &self,
        chat_id: ChatId,
        member: VerifyingKey,
    ) -> anyhow::Result<()> {
        let member = GroupMember::Individual(member);
        self.streams
            .space(chat_id.into())
            .await?
            .run(async move |space| space.remove(member.id()).await)
            .await??;
        Ok(())
    }

    pub async fn add_group_member(
        &self,
        chat_id: ChatId,
        member: VerifyingKey,
        access: p2panda_auth::Access,
    ) -> anyhow::Result<()> {
        if self.get_group_members(chat_id).await?.is_empty() {
            return Err(anyhow::anyhow!(
                "group must be known locally before adding member: {chat_id:?}"
            ));
        }

        let add = self
            .add_group_member_to_space(chat_id, member, access)
            .await?;

        let agent_id = self
            .projection
            .lookup_contact_by_device_id(DeviceId::from(member))
            .await?;
        if let Some(agent_id) = agent_id {
            // Tell existing group members about the new member's agent_id so
            // they can attribute its profile and messages to it.
            self.introduce_agents_to_group(
                chat_id,
                BTreeMap::from([(DeviceId::from(member), agent_id)]),
            )
            .await?;
            self.invite_to_group(chat_id, agent_id, add).await?;
        } else {
            tracing::warn!(
                "Contact not found (when adding group member): {:?}",
                DeviceId::from(member).aliased()
            );
        }

        Ok(())
    }

    pub async fn remove_group_member(
        &self,
        chat_id: ChatId,
        member: VerifyingKey,
    ) -> Result<(), RemoveGroupMemberError> {
        let member_id = DeviceId::from(member);
        if !self.has_other_admins(chat_id, member_id).await?
            && !self.is_only_member(chat_id, member_id).await?
        {
            return Err(RemoveGroupMemberError::LastAdmin);
        }

        self.remove_group_member_from_space(chat_id, member).await?;

        Ok(())
    }

    pub async fn promote_group_member_to_admin(
        &self,
        chat_id: ChatId,
        member: VerifyingKey,
    ) -> anyhow::Result<()> {
        if !self.is_admin(chat_id, self.device_id()).await? {
            return Err(anyhow::anyhow!(
                "only an admin can promote a member: {chat_id:?}"
            ));
        }

        let member = GroupMember::Individual(member);
        self.streams
            .space(chat_id.into())
            .await?
            .run(async move |space| space.promote(member.id(), AccessLevel::Manage).await)
            .await??;
        Ok(())
    }

    pub async fn get_group_members(
        &self,
        chat_id: ChatId,
    ) -> anyhow::Result<BTreeSet<(DeviceId, Access)>> {
        self.space_members(chat_id.into()).await
    }

    /// Every author's group-control operations for `chat_id`'s space
    pub async fn get_group_control_ops(
        &self,
        chat_id: ChatId,
    ) -> anyhow::Result<Vec<ReadOperation>> {
        let log_id = p2panda::spaces::group_log_id(space_group_id(chat_id.into()));
        let mut ops = Vec::new();
        for author in self.op_store.get_authors(log_id).await? {
            ops.extend(self.op_store.get_log(&author, &log_id, None).await?);
        }
        Ok(ops)
    }

    /// The space's current members, read from its group's state.
    pub async fn space_members(
        &self,
        topic: TopicId,
    ) -> anyhow::Result<BTreeSet<(DeviceId, Access)>> {
        let group_id = space_group_id(topic);
        #[allow(deprecated)]
        let members = self
            .streams
            .with_node(async |node| {
                let manager = node.spaces_manager();
                if !manager.has_group(group_id).await? {
                    return anyhow::Ok(vec![]);
                }
                let group = manager.group(group_id).created().await?;
                Ok(group.members().await?)
            })
            .await??;
        Ok(members
            .into_iter()
            .map(|(member, access)| {
                (
                    DeviceId::from(member),
                    Access {
                        conditions: None,
                        level: access.level,
                    },
                )
            })
            .collect())
    }

    async fn is_only_member(&self, chat_id: ChatId, member: DeviceId) -> anyhow::Result<bool> {
        let found_other_member = self
            .get_group_members(chat_id)
            .await?
            .iter()
            .any(|(m, _)| *m != member);

        Ok(!found_other_member)
    }

    async fn is_admin(&self, chat_id: ChatId, member: DeviceId) -> anyhow::Result<bool> {
        Ok(self
            .get_group_members(chat_id)
            .await?
            .contains(&(member, p2panda_auth::Access::manage())))
    }

    async fn has_other_admins(&self, chat_id: ChatId, exclude: DeviceId) -> anyhow::Result<bool> {
        let result = self
            .get_group_members(chat_id)
            .await?
            .iter()
            .any(|(member, access)| {
                *access == p2panda_auth::Access::manage() && *member != exclude
            });

        Ok(result)
    }

    /// "Joining" a chat means subscribing to messages for that chat.
    /// This needs to be accompanied by being added as a member of the chat Space by an existing member
    /// -- you're not fully a member until someone adds you.
    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, parent = None, fields(me = ?self.device_id().aliased())))]
    pub async fn join_chat_group(&self, chat_id: ChatId) -> anyhow::Result<()> {
        tracing::info!(?chat_id, "joined group");
        self.join_space(chat_id, SpaceType::GroupChat).await?;
        Ok(())
    }

    pub async fn join_space(&self, chat_id: ChatId, space_type: SpaceType) -> anyhow::Result<()> {
        tracing::info!(?chat_id, "joined space");
        self.local_store
            .register_space_as_subscribed(chat_id, space_type)
            .await?;
        self.bring_up_space(chat_id).await
    }

    /// Start syncing a space we hold a row for, and join its presence.
    pub(crate) async fn bring_up_space(&self, chat_id: ChatId) -> anyhow::Result<()> {
        self.initialize_space(*chat_id).await?;
        self.join_presence(chat_id).await?;
        Ok(())
    }

    pub async fn get_groups(&self) -> anyhow::Result<Vec<ChatId>> {
        self.projection.get_group_chat_ids().await
    }

    pub async fn keybundle(&self) -> anyhow::Result<p2panda::spaces::Member> {
        Ok(self
            .streams
            .with_node(async |node| node.me().await)
            .await??)
    }

    /// Wait until a valid spaces key bundle of `device_id` has reached us.
    pub async fn keybundle_of(&self, device_id: DeviceId) -> anyhow::Result<()> {
        let pending = self
            .streams
            .with_node(async |node| node.member(*device_id))
            .await?;
        pending.registered().await?;
        Ok(())
    }

    pub async fn save_keybundle(&self, keybundle: p2panda::spaces::Member) -> anyhow::Result<()> {
        self.streams
            .with_node(async |node| node.register_member(keybundle).await)
            .await??;
        Ok(())
    }

    pub async fn lookup_contact(&self, device_id: DeviceId) -> anyhow::Result<Option<AgentId>> {
        self.projection.lookup_contact_by_device_id(device_id).await
    }

    pub async fn is_accepted_contact(&self, device_id: DeviceId) -> anyhow::Result<bool> {
        Ok(match self.lookup_contact(device_id).await? {
            Some(agent_id) => self.accepted_contact_agent_ids().await?.contains(&agent_id),
            None => false,
        })
    }

    pub async fn all_contact_agent_ids(&self) -> anyhow::Result<BTreeSet<AgentId>> {
        self.projection.all_contact_agent_ids().await
    }

    /// The inboxes that are ours: the one advertised in our QR code, and the
    /// private ones minted for exchanges we started
    pub async fn my_inbox_topics(&self) -> anyhow::Result<HashSet<TopicId>> {
        let advertised = self.local_store.get_advertised_inbox_topics().await?;
        let reply = self.local_store.get_reply_inbox_topics().await?;
        Ok(advertised
            .into_iter()
            .chain(reply)
            .map(|inbox| *inbox.topic)
            .collect())
    }

    /// Agents added as contacts via the device group log (i.e. accepted
    /// contacts, unlike the projection's `devices` table which also records
    /// pre-accept contact requests).
    pub async fn accepted_contact_agent_ids(&self) -> anyhow::Result<BTreeSet<AgentId>> {
        Ok(self.accepted_contacts().await?.into_keys().collect())
    }

    /// The contact request we sent from any of our devices by scanning
    /// `device_id`'s code, whether or not their acceptance has reached us
    /// since. The newest one: a request that expired unanswered is sent again,
    /// and the code may carry a newer name by then.
    pub async fn outgoing_contact_request(
        &self,
        device_id: DeviceId,
    ) -> anyhow::Result<Option<PendingContactRequest>> {
        let log_id: LogId = self.device_group_topic().into();
        let mut newest: Option<(p2panda_core::Timestamp, PendingContactRequest)> = None;
        for author in self.op_store.get_authors(log_id).await? {
            for op in self.op_store.get_log(&author, &log_id, None).await? {
                let Ok(Some(body)) = op.body else { continue };
                let Ok(Payload::DeviceGroup(DeviceGroupPayload::PendingContactRequest(request))) =
                    Payload::try_from_body(&body)
                else {
                    continue;
                };
                if request.device_pubkey != device_id {
                    continue;
                }
                if newest
                    .as_ref()
                    .is_none_or(|(at, _)| op.header.extensions.timestamp() > *at)
                {
                    newest = Some((op.header.extensions.timestamp(), request));
                }
            }
        }
        Ok(newest.map(|(_, request)| request))
    }

    pub async fn subscribed_spaces(&self) -> anyhow::Result<std::collections::BTreeSet<TopicId>> {
        self.local_store.subscribed_spaces().await
    }

    /// Get all messages for a chat from the logs.
    ///
    /// In the real app, the interleaving of logs happens on the front end.
    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    #[cfg(feature = "testing")]
    pub async fn get_messages(
        &self,
        topic: impl Into<ChatId>,
    ) -> anyhow::Result<Vec<crate::chat::testing::ChatMessage>> {
        let chat_id = topic.into();
        let mut messages = vec![];

        let authors = self.op_store.get_authors(chat_id.into()).await?;

        for (header, payload) in self
            .op_store
            .get_interleaved_logs(chat_id.into(), authors.into_iter().collect())
            .await?
        {
            if let Some(Payload::Chat(ChatPayload::Message(message))) = payload {
                messages.push(crate::chat::testing::ChatMessage::new(message, &header));
            }
        }
        for (header, payload) in self.preaccept_chat_ops(chat_id).await? {
            if let Some(ChatPayload::Message(message)) = payload {
                messages.push(crate::chat::testing::ChatMessage::new(message, &header));
            }
        }

        Ok(messages)
    }

    /// Send a message to a chat, optionally with media and/or a previous message to reply to.
    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    pub async fn send_message(
        &self,
        topic: impl Into<ChatId>,
        message: impl Into<String>,
        media: Option<OutgoingMedia>,
        reply: Option<Hash>,
    ) -> Result<Header, SendMessageError> {
        let chat_id = self.current_chat_id(topic.into()).await?;

        if let Some(target) = reply {
            let valid_ops = self.valid_chat_ops(chat_id).await?;
            ReplyCandidate {
                target,
                self_hash: None,
            }
            .validate(&valid_ops)?;
        }

        let reply = match reply {
            Some(target) => Some(self.op_reference(chat_id, target).await?),
            None => None,
        };

        let meta = if let Some(media) = media {
            Some(
                self.store_media(chat_id.into(), SENTINEL_OP_HASH, media)
                    .await?,
            )
        } else {
            None
        };
        let lamport = self.next_lamport(chat_id).await?;
        let message = ChatMessageContent::new(message, meta.clone(), reply, lamport);
        let header = self.send_message_raw(chat_id, message).await?;
        if let Some(bundle) = meta {
            let topic_id: TopicId = chat_id.into();
            for item in bundle.iter() {
                if let Err(err) = self
                    .require_blob_sync()?
                    .retag_blob(topic_id, self.device_id(), header.hash(), item.hash())
                    .await
                {
                    tracing::warn!(?err, "failed to retag blob after operation creation");
                }
            }
        }
        Ok(header)
    }

    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    pub async fn send_message_raw(
        &self,
        topic: impl Into<ChatId>,
        message: ChatMessageContent,
    ) -> anyhow::Result<Header> {
        let topic = topic.into();

        let header = self
            .publish_chat(topic, ChatPayload::Message(message))
            .await?;

        Ok(header)
    }

    /// One greater than the highest message `lamport` processed in this topic
    /// (see `ChatMessageContent::lamport`), read from the projection's
    /// `chat_lamports` table, which `OpProjection::reduce` keeps as a
    /// monotonic per-topic maximum over every processed message — own and
    /// received alike — so the counter survives restarts and absorbs peers'
    /// counters without a log scan.
    async fn next_lamport(&self, topic: ChatId) -> anyhow::Result<u64> {
        Ok(self
            .projection
            .max_chat_lamport(topic.into())
            .await?
            .saturating_add(1))
    }

    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    pub async fn add_reaction(
        &self,
        topic: impl Into<ChatId>,
        target: Hash,
        emoji: Option<String>,
    ) -> anyhow::Result<Header> {
        let topic = self.current_chat_id(topic.into()).await?;
        let reaction = ChatReaction {
            emoji: Secret::new(emoji),
            target: self.op_reference(topic, target).await?,
        };
        let header = self
            .publish_chat(topic, ChatPayload::Reaction(reaction))
            .await?;

        Ok(header)
    }

    /// Edit the text content of a previously-sent message.
    ///
    /// `edit_hash` must refer to a `Message` or `EditMessage` operation in this
    /// chat authored by us, within the edit window, and not already edited. The
    /// edit is validated before publishing; see [`EditError`](crate::EditError).
    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    pub async fn edit_message(
        &self,
        topic: impl Into<ChatId>,
        edit_hash: Hash,
        message: impl Into<String>,
    ) -> Result<Header, EditMessageError> {
        let topic = self.current_chat_id(topic.into()).await?;
        let valid_ops = self.valid_chat_ops(topic).await?;
        let now = u64::from(p2panda_core::Timestamp::now());
        EditCandidate {
            target: edit_hash,
            editor: self.device_id(),
            timestamp: now,
            self_hash: None,
        }
        .validate(&valid_ops)?;

        let header = self
            .publish_chat(
                topic,
                ChatPayload::EditMessage {
                    message: Secret::new(message.into()),
                    target: self.op_reference(topic, edit_hash).await?,
                },
            )
            .await?;

        Ok(header)
    }

    /// The stable reference to an operation we have processed in a chat, for
    /// naming it in a payload.
    pub async fn op_reference(
        &self,
        chat_id: impl Into<ChatId>,
        hash: Hash,
    ) -> anyhow::Result<OpReference> {
        self.recorded_op_reference(chat_id.into().into(), hash)
            .await?
            .ok_or_else(|| anyhow::anyhow!("no reference recorded for operation {hash}"))
    }

    /// The stable reference to an operation, `None` if we have not processed
    /// it in `topic`.
    pub async fn recorded_op_reference(
        &self,
        topic: TopicId,
        hash: Hash,
    ) -> anyhow::Result<Option<OpReference>> {
        self.projection
            .op_reference(topic, hash, HashFnId::ContentV1)
            .await
    }

    /// The stable reference to every operation we have processed in `topic`.
    pub async fn recorded_op_references(
        &self,
        topic: TopicId,
    ) -> anyhow::Result<HashMap<Hash, OpReference>> {
        let references = self.projection.op_references(topic).await?;
        Ok(references
            .into_iter()
            .filter(|(_, reference)| reference.hash_fn == HashFnId::ContentV1)
            .collect())
    }

    /// The operation `reference` names in a chat, if we have processed one:
    /// the first of [`OpProjection::resolve_op_reference`] when it was
    /// published into the chat repeatedly.
    async fn resolve_op_reference(
        &self,
        chat_id: ChatId,
        reference: &OpReference,
    ) -> anyhow::Result<Option<Hash>> {
        let resolved = self
            .projection
            .resolve_op_reference(chat_id.into(), reference)
            .await?;
        Ok(resolved.into_iter().next())
    }

    /// Publish any chat operation the way a message is published. For testing
    /// how the receiving side handles one its author should not have sent.
    #[cfg(any(test, feature = "testing"))]
    pub async fn publish_chat_raw(
        &self,
        topic: impl Into<ChatId>,
        payload: ChatPayload,
    ) -> anyhow::Result<Header> {
        self.publish_chat(topic.into(), payload).await
    }

    /// Publish a payload into our device group as written. For testing how
    /// one written under other circumstances is processed.
    #[cfg(any(test, feature = "testing"))]
    pub async fn publish_device_group_raw(
        &self,
        payload: DeviceGroupPayload,
    ) -> anyhow::Result<Header> {
        self.publish(
            self.device_group_topic(),
            Payload::DeviceGroup(payload),
            None,
        )
        .await
    }

    /// The operation each reference recorded in a chat names, as
    /// [`Self::resolve_op_reference`] resolves it.
    async fn referenced_ops(&self, chat_id: ChatId) -> anyhow::Result<HashMap<OpReference, Hash>> {
        let mut referenced = HashMap::new();
        for (hash, reference) in self.projection.op_references(chat_id.into()).await? {
            referenced.entry(reference).or_insert(hash);
        }
        Ok(referenced)
    }

    /// Publish an edit without validating it. For testing the receiving-side
    /// handling of invalid edits, which the author-side validation would
    /// otherwise prevent from ever being created.
    #[cfg(any(test, feature = "testing"))]
    pub async fn edit_message_raw(
        &self,
        topic: impl Into<ChatId>,
        target: OpReference,
        message: impl Into<String>,
    ) -> anyhow::Result<Header> {
        let header = self
            .publish_chat(
                topic.into(),
                ChatPayload::EditMessage {
                    message: Secret::new(message.into()),
                    target,
                },
            )
            .await?;

        Ok(header)
    }

    /// Delete a previously-sent message for everyone in the chat.
    ///
    /// `target` must be the most recent edit of the message (or the message
    /// itself when unedited), authored by us, within the delete window, and not
    /// already deleted. The full edit chain is collected and published in a
    /// `DeleteMessage` payload; processing it tombstones every operation in the
    /// chain. See [`DeleteError`](crate::chat::DeleteError).
    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    pub async fn delete_message_for_everyone(
        &self,
        topic: impl Into<ChatId>,
        target: Hash,
    ) -> Result<Header, DeleteMessageError> {
        let topic = self.current_chat_id(topic.into()).await?;
        let ops = self.valid_chat_ops(topic).await?;
        let hashes = collect_deletable_edit_chain(&ops, &target)?;
        let now = u64::from(p2panda_core::Timestamp::now());
        DeleteCandidate {
            hashes: hashes.clone(),
            deleter: self.device_id(),
            delete_timestamp: now,
            self_hash: None,
        }
        .validate(&ops)?;

        let mut targets = BTreeSet::new();
        for hash in hashes {
            targets.insert(self.op_reference(topic, hash).await?);
        }

        let header = self
            .publish_chat(topic, ChatPayload::DeleteMessage { targets })
            .await?;

        Ok(header)
    }

    /// Delete a previously-sent message only for my own device group.
    ///
    /// Unlike [`Self::delete_message_for_everyone`], which requires the tip of
    /// the edit chain, `target` here may be any operation in the chain — it is
    /// resolved back to the original message before publishing, so the whole
    /// chain is captured whichever version the caller names.
    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    pub async fn delete_message_for_me(
        &self,
        topic: impl Into<ChatId>,
        target: Hash,
    ) -> Result<Header, DeleteMessageError> {
        let chat_id = self.current_chat_id(topic.into()).await?;
        let ops = self.valid_chat_ops(chat_id).await?;
        // Resolve to the original message when we can, but fall back to the raw
        // target when its body is gone (already deleted for everyone) — such an
        // op isn't in `valid_chat_ops`, and delete-for-me should still just
        // remove it locally instead of erroring. Pruning guarantees every edit
        // in `ops` has its target, so resolution fails only when `target`
        // itself is absent, leaving nothing to walk back through.
        //
        // TODO: ACID: this is something to tighten up when revisiting tombstone logic.
        let root = resolve_message_root(&ops, &target).unwrap_or(target);
        let message = self.op_reference(chat_id, root).await?;
        let chat = self.projection.chat_ref(chat_id).await?;

        let header = self
            .publish(
                self.device_group_topic(),
                Payload::DeviceGroup(DeviceGroupPayload::DeleteForMe(
                    crate::payload::DeleteForMePayload { chat, message },
                )),
                Some(&format!("delete_message_for_me({:?})", chat_id.aliased())),
            )
            .await?;

        Ok(header)
    }

    /// Every tombstone in a chat, paired with why it was tombstoned. The
    /// frontend uses this to drop delete-for-me messages (and their edits) from
    /// view while keeping the delete-for-everyone placeholders.
    pub async fn chat_tombstones(
        &self,
        chat_id: impl Into<ChatId>,
    ) -> anyhow::Result<HashMap<Hash, crate::stores::TombstoneReason>> {
        let chat_id = self.current_chat_id(chat_id.into()).await?;
        self.projection.tombstones(chat_id.into()).await
    }

    /// Publish a delete without validating it. For testing the receiving-side
    /// handling of invalid deletes, which the author-side validation would
    /// otherwise prevent from ever being created.
    #[cfg(any(test, feature = "testing"))]
    pub async fn delete_message_raw(
        &self,
        topic: impl Into<ChatId>,
        targets: BTreeSet<OpReference>,
    ) -> anyhow::Result<Header> {
        let header = self
            .publish_chat(topic.into(), ChatPayload::DeleteMessage { targets })
            .await?;

        Ok(header)
    }

    /// Collect all chat operations in a topic, reduced to the fields edit
    /// validation needs, keyed by operation hash.
    //
    // TODO: performance: this triggers a full log traversal on processing every
    // edit operation. We can improve this by building up the parallel ChatOp list
    // reduced state as part of the ACID refactors.
    pub(crate) async fn valid_chat_ops(&self, topic: ChatId) -> anyhow::Result<ValidChatOps> {
        let log_id = LogId::from(topic);
        let authors = self.op_store.get_authors(log_id).await?;
        let referenced = self.referenced_ops(topic).await?;

        let mut ops = std::collections::HashMap::new();
        for author in authors {
            for op in self.op_store.get_log(&author, &log_id, None).await? {
                let Ok(Some(body)) = &op.body else {
                    continue;
                };
                let Ok(Payload::Chat(chat)) = Payload::try_from_body(body) else {
                    continue;
                };
                if let Some(chat_op) = chat_op(&referenced, &op.header, chat) {
                    ops.insert(op.header.hash(), chat_op);
                }
            }
        }
        for (header, chat) in self.preaccept_chat_ops(topic).await? {
            let Some(chat) = chat else {
                continue;
            };
            if let Some(chat_op) = chat_op(&referenced, &header, chat) {
                ops.insert(header.hash(), chat_op);
            }
        }

        let mut ops = ValidChatOps::new(ops);
        ops.prune();
        Ok(ops)
    }

    /// Return every edit operation in the topic that passes validation — i.e.
    /// the edits a receiving node would honor rather than ignore. Mirrors the
    /// rule applied in `process_app`, exposed for tests.
    #[cfg(any(test, feature = "testing"))]
    pub async fn valid_edits(
        &self,
        topic: impl Into<ChatId>,
    ) -> anyhow::Result<Vec<crate::chat::ValidEdit>> {
        let topic = topic.into();
        let valid_ops = self.valid_chat_ops(topic).await?;
        let log_id = LogId::from(topic);
        let authors = self.op_store.get_authors(log_id).await?;

        let mut edits = Vec::new();
        for author in authors {
            for op in self.op_store.get_log(&author, &log_id, None).await? {
                let Ok(Some(body)) = &op.body else {
                    continue;
                };
                let Ok(Payload::Chat(ChatPayload::EditMessage { message, .. })) =
                    Payload::try_from_body(body)
                else {
                    continue;
                };
                let op_hash = op.header.hash();
                if let Some(ChatOp {
                    kind: ChatOpKind::Edit(target),
                    ..
                }) = valid_ops.get(&op_hash)
                {
                    edits.push(crate::chat::ValidEdit {
                        op_hash,
                        target: *target,
                        text: message.into_inner(),
                    });
                }
            }
        }

        Ok(edits)
    }

    /// Return every message in the topic carrying a reply annotation that
    /// passes receiving-side validation — i.e. the replies an honest node
    /// would render as quotes rather than ignore. Mirrors the rule applied in
    /// `process_app`, exposed for tests.
    #[cfg(any(test, feature = "testing"))]
    pub async fn valid_replies(
        &self,
        topic: impl Into<ChatId>,
    ) -> anyhow::Result<Vec<crate::chat::ValidReply>> {
        let topic = topic.into();
        let valid_ops = self.valid_chat_ops(topic).await?;
        let log_id = LogId::from(topic);
        let authors = self.op_store.get_authors(log_id).await?;

        let mut replies = Vec::new();
        for author in authors {
            for op in self.op_store.get_log(&author, &log_id, None).await? {
                let Ok(Some(body)) = &op.body else {
                    continue;
                };
                let Ok(Payload::Chat(ChatPayload::Message(message))) = Payload::try_from_body(body)
                else {
                    continue;
                };
                let op_hash = op.header.hash();
                let Some(ChatOp {
                    kind:
                        ChatOpKind::Message {
                            reply: Some(target),
                        },
                    ..
                }) = valid_ops.get(&op_hash)
                else {
                    continue;
                };
                replies.push(crate::chat::ValidReply {
                    op_hash,
                    target: *target,
                    text: message.message().to_string(),
                });
            }
        }

        Ok(replies)
    }

    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    pub async fn set_group_info(
        &self,
        chat_id: ChatId,
        info: crate::GroupInfo,
    ) -> anyhow::Result<Header> {
        let header = self
            .publish(chat_id, Payload::Chat(ChatPayload::GroupInfo(info)), None)
            .await?;

        Ok(header)
    }

    /// Returns the most recent `GroupInfo` payload in this topic's logs, or
    /// `None` if no member has authored one yet. "Most recent" is
    /// `(timestamp, seq_num)` across all author logs — matches the resolution
    /// in `GroupChatStore.info` on the frontend.
    pub async fn get_group_info(
        &self,
        topic_id: TopicId,
    ) -> anyhow::Result<Option<crate::GroupInfo>> {
        let log_id = crate::topic::application_log_id(topic_id);
        let authors = self.op_store.get_authors(log_id).await?;
        let mut latest: Option<(Header, crate::GroupInfo)> = None;
        for author in authors {
            for op in self.op_store.get_log(&author, &log_id, None).await? {
                let Ok(Some(body)) = op.body else { continue };
                let Ok(Payload::Chat(ChatPayload::GroupInfo(info))) = Payload::try_from_body(&body)
                else {
                    continue;
                };
                let is_later = match &latest {
                    None => true,
                    Some((h, _)) => {
                        op.header.extensions.timestamp() > h.extensions.timestamp()
                            || (op.header.extensions.timestamp() == h.extensions.timestamp()
                                && op.header.seq_num > h.seq_num)
                    }
                };
                if is_later {
                    latest = Some((op.header, info));
                }
            }
        }
        Ok(latest.map(|(_, d)| d))
    }

    /// Abort the stream processing background task, allowing database handles to be released.
    pub async fn shutdown(&self) -> Result<(), ShutdownError> {
        // Stop any deferred stored-topic initialization before we tear down
        // the p2panda node or clear mailboxes, so it cannot race SQLite pool closure
        // or re-insert topics into mailboxes after clear().
        if let Some(handle) = self.stored_topics_init_handle.lock().await.take() {
            handle.abort();
            let _ = handle.await;
        }

        // While the network is still up, so peers see us leave instead of timing us out.
        self.online_peers.leave_all().await;

        // Stop polling mailboxes so the manager loop stops issuing OpStore queries.
        self.mailboxes.clear().await;

        // Drops the p2panda node, stopping its network actors before the pool
        // they share with the op store closes below.
        self.streams.shutdown().await;

        if let Err(err) = self.processor_cancel_tx.send(()).await {
            tracing::warn!(
                "failed to send cancel signal to application processor: {}",
                err
            );
            return Err(ShutdownError::ProcessorCancel(Box::new(err)));
        }

        if let Some(handle) = self.processor_handle.lock().await.take() {
            let _ = handle.await;
        }

        if let Some(handle) = self.blob_fetch_handle.lock().await.take() {
            handle.abort();
        }

        if let Some(handle) = self.message_ack_handle.lock().await.take() {
            handle.abort();
        }

        if let Some(handle) = self.network_change_handle.lock().await.take() {
            handle.abort();
        }

        self.mailboxes.close().await;

        // File locks first, slow best-effort endpoint close last, each
        // time-bounded so a rebuild isn't held up by either.

        // iroh-blobs redb store; all blob-touching loops are aborted above
        // so nothing else is using it now. Absent when blob sync is disabled
        // (the push extension), which never opens it.
        if let Some(blob_sync) = &self.blob_sync {
            match tokio::time::timeout(
                std::time::Duration::from_secs(5),
                blob_sync.blobs.store().shutdown(),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(err)) => tracing::warn!("failed to shut down blob store: {err:?}"),
                Err(_) => tracing::warn!("timed out shutting down blob store"),
            }
        }

        // Close pools last. SqlitePool clones share state, so one `close()` on
        // each store drains every connection that store ever handed out; the
        // manager owns its own mailbox-pool close and already did it above.
        self.local_store.close().await;
        self.op_store.close().await;

        // Holds only sockets (no file lock), so it goes last. Dropping the
        // p2panda node in `streams.shutdown()` does not close its endpoint, so
        // this is the only close. A node with no networking layer never opened
        // one.
        if let Some(endpoint) = &self.endpoint {
            match endpoint.endpoint().await {
                Ok(endpoint) => {
                    if tokio::time::timeout(std::time::Duration::from_secs(3), endpoint.close())
                        .await
                        .is_err()
                    {
                        tracing::warn!("timed out closing iroh endpoint");
                    }
                }
                Err(err) => tracing::warn!("failed to resolve iroh endpoint for close: {err:?}"),
            }
        }

        Ok(())
    }

    /// Register a contact, identified by their device pubkey, as a bootstrap
    /// peer. Safe to call repeatedly.
    ///
    /// The inbox our own request was sent to stays until the contact is
    /// recorded: what we write before that still goes into our preaccept log.
    pub(crate) async fn establish_contact(&self, device_id: DeviceId) -> Result<(), Error> {
        // Register the contact as a bootstrap so p2panda discovery can reach it
        // directly over the internet (relay + pkarr), rather than depending on a
        // mutually-reachable mailbox to introduce the two nodes.
        self.register_bootstrap_node(*device_id)
            .await
            .map_err(|e| Error::RegisterBootstrap(e.to_string()))?;
        Ok(())
    }

    /// Store someone as a contact, and:
    /// - register their spaces keybundle so we can add them to spaces
    /// - subscribe to their inbox
    /// - store them in the contacts map
    /// - send an invitation to them to do the same
    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    pub async fn add_contact(
        &self,
        contact: AddContactQrCode,
    ) -> Result<AddContactResult, AddContactError> {
        tracing::debug!(
            device_pub_key = ?contact.device_pubkey.aliased(),
            "adding contact",
        );

        if contact.device_pubkey == self.device_id() {
            return Err(AddContactError::CannotAddSelf);
        }

        // If they're already a contact, or we're still serving a contact request
        // to this device, don't publish a duplicate request or pending marker.
        // Return the existing direct-chat topic id so the caller can navigate
        // there. Once a request expired unanswered, a new scan starts a fresh
        // exchange, which replaces the old request: only an acceptance on the
        // new reply topic counts, and one of the old request is ignored.
        if self
            .is_accepted_contact(contact.device_pubkey)
            .await
            .map_err(|e| Error::GetActiveInboxes(e.to_string()))?
            || self
                .has_standing_request_to(contact.device_pubkey)
                .await
                .map_err(|e| Error::GetActiveInboxes(e.to_string()))?
        {
            let direct_chat_id = self
                .known_direct_chat_id(contact.device_pubkey)
                .await
                .map_err(|e| AddContactError::CreateDirectChat(e.to_string()))?;
            return Ok(AddContactResult::AlreadyRequested(direct_chat_id));
        }

        // Register the scanned contact as a bootstrap so p2panda discovery can
        // reach it directly over the internet (relay + pkarr), rather than
        // depending on a mutually-reachable mailbox to introduce the two nodes.
        self.register_bootstrap_node(*contact.device_pubkey)
            .await
            .map_err(|e| Error::RegisterBootstrap(e.to_string()))?;

        // SPACES: Register the member in the spaces manager

        let inbox_topic = InboxTopic::from_nonce(
            &contact.device_pubkey,
            &contact.inbox_nonce,
            Utc::now() + self.config.contact_code_expiry,
        );

        // TODO: use all of this commented out stuff when spaces are possible again
        // // XXX: there should be a better way to wait for the device group to be created,
        // //      and this may never happen if the contact is not online.
        // let mut attempts = 0;
        // loop {
        //     if let Some(group) = self.manager.group(contact.chat_actor_id).await? {
        //         if group
        //             .members()
        //             .await?
        //             .iter()
        //             .map(|(id, _)| *id)
        //             .any(|id| id == member_id)
        //         {
        //             break;
        //         }
        //     }

        //     // // see https://github.com/p2panda/p2panda/pull/871
        //     // if let Some(space) = self.manager.space(contact.device_space_id.into()).await? {
        //     //     if space
        //     //         .members()
        //     //         .await?
        //     //         .iter()
        //     //         .map(|(id, _)| *id)
        //     //         .any(|id| id == member_id)
        //     //     {
        //     //         break;
        //     //     }
        //     // }

        //     tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        //     attempts += 1;
        //     if attempts > 20 {
        //         return Err(anyhow!(
        //             "Failed to register contact's device group in 5s. Try again later."
        //         ));
        //     }
        // }
        // // XXX: need sleep a little more for all the messages to be processed
        // tokio::time::sleep(std::time::Duration::from_millis(3000)).await;

        // Our request lives only on this (possibly shared) inbox, so we keep
        // serving it across restarts — but only until the owner accepts or the
        // first restart after the code expires, not for good like the owner does.
        // TODO: make this more private. Rejoining the inbox's gossip overlay
        // shows us to (and syncs us the requests of) everyone else who scanned
        // the same QR; sync the topic only with its owner's node instead, and
        // drop the other scanners' requests we synced meanwhile.
        self.local_store
            .add_requested_inbox_topic(inbox_topic.clone(), contact.device_pubkey)
            .await
            .map_err(|e| Error::AddActiveInbox(format!("{e}")))?;
        self.initialize_stream(*inbox_topic.topic)
            .await
            .map_err(|e| Error::InitializeTopic(e.to_string()))?;

        // Mint a private reply inbox for this exchange and listen on it for
        // the owner's ack, so other scanners of the same QR never share a
        // return channel with us.
        let reply_inbox = InboxTopic {
            topic: Topic::inbox().alias_named(&format!(
                "reply_inbox({:?},peer={})",
                self.device_id().aliased(),
                &hex::encode(&contact.device_pubkey.as_bytes()[..4])
            )),
            expires_at: Utc::now() + self.config.contact_code_expiry,
        };

        self.local_store
            .add_reply_inbox_topic(reply_inbox.clone(), contact.device_pubkey)
            .await
            .map_err(|e| Error::AddActiveInbox(format!("{e}")))?;
        self.initialize_stream(*reply_inbox.topic)
            .await
            .map_err(|e| Error::InitializeTopic(e.to_string()))?;
        let Some(profile) = self
            .my_profile()
            .await
            .map_err(|e| Error::AuthorOperation(e.to_string()))?
        else {
            return Err(AddContactError::ProfileNotCreated);
        };

        let keybundle = self
            .keybundle()
            .await
            .map_err(|e| Error::AuthorOperation(e.to_string()))?;

        // No space exists until the request is accepted.
        let direct_chat_topic_id =
            crate::pending_direct_chat_id(self.device_id(), contact.device_pubkey);

        let request = self
            .sealed_payload(
                inbox_topic.topic,
                contact.device_pubkey,
                &InboxPlaintext::ContactRequest {
                    profile,
                    keybundle,
                    agent_id: self.agent_id(),
                    reply_topic: reply_inbox.topic.clone(),
                    expires_at: u64::from(p2panda_core::Timestamp::now())
                        + self
                            .config
                            .contact_code_expiry
                            .num_microseconds()
                            .unwrap_or(0) as u64,
                },
            )
            .map_err(|e| Error::AuthorOperation(e.to_string()))?;
        self.publish_contact_exchange(inbox_topic.topic, request)
            .await
            .map_err(|e| Error::AuthorOperation(e.to_string()))?;

        // Record a pending request in our own device group so the UI can show a
        // placeholder chat until the owner's ack arrives. Keyed on the owner's
        // device pubkey, since we don't know their agent id yet.
        self.publish(
            self.device_group_topic(),
            Payload::DeviceGroup(DeviceGroupPayload::PendingContactRequest(
                PendingContactRequest {
                    device_pubkey: contact.device_pubkey,
                    profile_name: contact.profile_name,
                    direct_chat_topic_id,
                },
            )),
            Some(&format!(
                "add_contact/pending({:?})",
                contact.device_pubkey.aliased()
            )),
        )
        .await
        .map_err(|e| Error::AuthorOperation(e.to_string()))?;

        Ok(AddContactResult::NewRequest(direct_chat_topic_id))
    }

    /// Record a mutual contact by publishing the contact marker into our own
    /// device group. Contact establishment (mapping, topics, bootstrap) is done
    /// separately via [`Self::establish_contact`].
    pub(crate) async fn publish_add_contact(
        &self,
        agent_id: AgentId,
        peer: DeviceId,
        direct_chat_topic_id: ChatId,
    ) -> Result<(), Error> {
        self.publish(
            self.device_group_topic(),
            Payload::DeviceGroup(DeviceGroupPayload::AddContact {
                agent_id,
                direct_chat_topic_id,
                device_pubkey: peer,
            }),
            Some(&format!("add_contact({:?})", agent_id.aliased())),
        )
        .await
        .map_err(|e| Error::AuthorOperation(e.to_string()))?;
        Ok(())
    }

    /// Accept a contact request that was received over our advertised inbox.
    /// On receipt we only recorded the requester's identity + profile locally;
    /// accepting now performs the network establishment we deliberately deferred
    /// — registering the requester as a bootstrap node and subscribing to their
    /// topics — replies with our profile (which also signals acceptance so the
    /// requester can complete their side), creates the space of the direct
    /// chat with the two of us in it, and publishes the contact marker.
    /// Returns that space, which the chat goes by from now on.
    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    pub async fn accept_contact(&self, agent_id: AgentId) -> Result<ChatId, AddContactError> {
        // The requester's device was mapped to their agent_id when the request
        // arrived; recover it to establish their network presence.
        let device_pubkey = self
            .projection
            .lookup_contact_by_agent_id(agent_id)
            .await
            .map_err(|e| Error::AuthorOperation(e.to_string()))?
            .ok_or_else(|| {
                AddContactError::CreateDirectChat(format!(
                    "no pending contact request found for agent {:?}",
                    agent_id.aliased()
                ))
            })?;
        if !self
            .projection
            .can_accept_request(self.device_id(), device_pubkey)
            .await
            .map_err(|e| Error::AuthorOperation(e.to_string()))?
        {
            return Err(AddContactError::CreateDirectChat(format!(
                "the contact request of agent {:?} was replaced by ours",
                agent_id.aliased()
            )));
        }

        // An acceptance that is sent again has to name the same space.
        let _accepting = self.contact_acceptance.lock().await;
        let accepted = self
            .projection
            .accepted_direct_chat(device_pubkey)
            .await
            .map_err(|e| AddContactError::CreateDirectChat(e.to_string()))?;
        let is_contact = self
            .is_accepted_contact(device_pubkey)
            .await
            .map_err(|e| AddContactError::CreateDirectChat(e.to_string()))?;
        // When our requests crossed, only one of us two accepts, so that only
        // one space gets created.
        let crossed = self
            .projection
            .requests_crossed(self.device_id(), device_pubkey)
            .await
            .map_err(|e| AddContactError::CreateDirectChat(e.to_string()))?;
        if accepted.is_none() && crossed && !self.answers_crossed_requests_with(device_pubkey) {
            return Err(AddContactError::CreateDirectChat(format!(
                "the contact request of agent {:?} crossed ours, and is theirs to answer",
                agent_id.aliased()
            )));
        }
        self.establish_contact(device_pubkey).await?;
        let direct_chat_topic = match accepted {
            Some(space) if is_contact => return Ok(space),
            Some(space) => space,
            None => self
                .create_direct_chat_space(device_pubkey)
                .await
                .map_err(|e| AddContactError::CreateDirectChat(e.to_string()))?,
        };

        // Reply to the requester with our profile over their private reply
        // topic. This is the point at which we first disclose our profile and
        // signals that we accepted, letting them complete the exchange.
        if let Some(reply_topic) = self
            .find_contact_request_reply_topic(agent_id, device_pubkey)
            .await
            .map_err(|e| Error::AuthorOperation(e.to_string()))?
        {
            self.reply_to_contact_request(reply_topic, device_pubkey, direct_chat_topic)
                .await?;
        } else {
            tracing::warn!(
                agent_id = ?agent_id.aliased(),
                "accepted contact but found no request to reply to"
            );
        }

        self.complete_acceptance_in(device_pubkey, agent_id, direct_chat_topic)
            .await
            .map_err(|e| AddContactError::CreateDirectChat(e.to_string()))?;
        Ok(direct_chat_topic)
    }

    /// Finish the exchange once the contact request between us and `peer` is
    /// accepted, whoever accepted: join the space the acceptor created for
    /// our direct chat, record them as a contact, and show up in the chat.
    ///
    /// Recording the contact is what marks this as done. Until then it runs
    /// again whenever the acceptance is reduced and on every start, so one
    /// that was interrupted is finished later.
    pub(crate) async fn complete_accepted_request(
        &self,
        peer: DeviceId,
        agent_id: AgentId,
    ) -> anyhow::Result<()> {
        let Some(direct_chat_id) = self.projection.accepted_direct_chat(peer).await? else {
            anyhow::bail!(
                "the acceptance of {:?} names no usable space",
                peer.aliased()
            );
        };
        self.complete_acceptance_in(peer, agent_id, direct_chat_id)
            .await
    }

    async fn complete_acceptance_in(
        &self,
        peer: DeviceId,
        agent_id: AgentId,
        direct_chat_id: ChatId,
    ) -> anyhow::Result<()> {
        let _completing = self.accept_completion.lock().await;
        if !self.accepted_contact_agent_ids().await?.contains(&agent_id) {
            self.join_space(direct_chat_id, SpaceType::DirectChat)
                .await?;
            self.publish_add_contact(agent_id, peer, direct_chat_id)
                .await?;
            // Our admission may have been processed before the contact was recorded.
            self.spawn_missing_profile_push(direct_chat_id);
            // Messages they sent before we recorded the acceptance were processed
            // but dropped by the ack filter; now that they are a contact, cover them.
            self.mark_ack_topic_dirty(direct_chat_id);
        }
        // Only now that we write into the space do we stop serving the inbox
        // our own request and preaccept log were sent to.
        self.local_store
            .remove_requested_inbox_topics_of(peer)
            .await?;
        Ok(())
    }

    /// Returns true if we have an unexpired outgoing contact request to
    /// `device_pubkey` (i.e. we scanned their code and are awaiting their ack).
    pub async fn has_outgoing_pending_request(&self, device_id: DeviceId) -> anyhow::Result<bool> {
        self.local_store
            .has_unexpired_reply_inbox_for(device_id)
            .await
    }

    /// Scan our advertised inbox logs for a pending [`InboxPlaintext::ContactRequest`]
    /// from `agent_id`'s `device_id` and return its private reply topic, so [`Self::accept_contact`]
    /// can send our acceptance there. Returns `None` if no matching request is stored.
    async fn find_contact_request_reply_topic(
        &self,
        agent_id: AgentId,
        device_id: DeviceId,
    ) -> anyhow::Result<Option<Topic<kind::Inbox>>> {
        // Only the requester's own log: anyone holding a shared code can publish
        // a request claiming their agent id. A requester whose request expired
        // unanswered can send another, with a new reply topic: answer the latest.
        // The requester picks the reply topic, so one naming an inbox we already
        // have would take it over: such a request is not answered.
        let mut latest = None;
        for inbox in self.local_store.get_advertised_inbox_topics().await? {
            let log_id = crate::topic::contact_requests_log_id(*inbox.topic);
            for op in self.op_store.get_log(&device_id, &log_id, None).await? {
                let Ok(Some(body)) = op.body else { continue };
                let Ok(Payload::Inbox(sealed)) = Payload::try_from_body(&body) else {
                    continue;
                };
                let Ok(InboxPlaintext::ContactRequest {
                    agent_id: req_agent,
                    reply_topic,
                    ..
                }) = self.open_sealed_payload(*inbox.topic, device_id, &sealed)
                else {
                    continue;
                };
                if req_agent == agent_id
                    && latest
                        .as_ref()
                        .is_none_or(|(ts, _)| op.header.extensions.timestamp() > *ts)
                    && self.is_unanswered_reply_topic(reply_topic).await?
                {
                    latest = Some((op.header.extensions.timestamp(), reply_topic));
                }
            }
        }
        Ok(latest.map(|(_, reply_topic)| reply_topic))
    }

    /// Whether a contact request of ours to `peer` is published and its code
    /// has not expired. The inbox's row is written before the request is
    /// published, so the row alone does not say the request was sent.
    async fn has_standing_request_to(&self, peer: DeviceId) -> anyhow::Result<bool> {
        let now = Utc::now();
        for (inbox, owner) in self
            .local_store
            .get_requested_inbox_topics_with_owner()
            .await?
        {
            if owner != peer || inbox.expires_at < now {
                continue;
            }
            let log_id = crate::topic::contact_requests_log_id(*inbox.topic);
            let requests = self
                .op_store
                .get_log(&self.device_id(), &log_id, None)
                .await?;
            if !requests.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether a contact request naming `reply_topic` still awaits our
    /// answer there. One naming a topic we hold for something else is never
    /// answered.
    async fn is_unanswered_reply_topic(
        &self,
        reply_topic: Topic<kind::Inbox>,
    ) -> anyhow::Result<bool> {
        match self.local_store.held_topic(*reply_topic).await? {
            None => Ok(true),
            Some(HeldTopic::ReplyInbox(_, ReplyInboxSide::Theirs { .. })) => {
                let answered = self
                    .op_store
                    .get_log_heights(&reply_topic.into())
                    .await?
                    .contains_key(&self.device_id());
                Ok(!answered)
            }
            Some(_) => Ok(false),
        }
    }

    /// Reply to an incoming contact request by sending our profile to the
    /// scanner's private reply topic, so the scanner learns it immediately over
    /// the inbox rather than waiting for chat sync. We stay subscribed
    /// to the reply topic across restarts, since without a mailbox the scanner
    /// can only sync it from us.
    pub(crate) async fn reply_to_contact_request(
        &self,
        reply_topic: Topic<kind::Inbox>,
        requester: DeviceId,
        direct_chat_id: ChatId,
    ) -> Result<(), Error> {
        let Some(profile) = self
            .my_profile()
            .await
            .map_err(|e| Error::AuthorOperation(e.to_string()))?
        else {
            return Ok(());
        };
        let reply_inbox = InboxTopic {
            topic: reply_topic,
            expires_at: Utc::now() + self.config.contact_code_expiry,
        };
        self.local_store
            .add_accepted_inbox_topic(reply_inbox, requester)
            .await
            .map_err(|e| Error::AddActiveInbox(format!("{e}")))?;
        self.initialize_stream(*reply_topic)
            .await
            .map_err(|e| Error::InitializeTopic(e.to_string()))?;
        let keybundle = self
            .keybundle()
            .await
            .map_err(|e| Error::AuthorOperation(e.to_string()))?;
        let accept = self
            .sealed_payload(
                reply_topic,
                requester,
                &InboxPlaintext::ContactRequestAccept {
                    profile,
                    keybundle,
                    agent_id: self.agent_id(),
                    direct_chat_id,
                },
            )
            .map_err(|e| Error::AuthorOperation(e.to_string()))?;
        self.publish_contact_exchange(reply_topic, accept)
            .await
            .map_err(|e| Error::AuthorOperation(e.to_string()))?;
        Ok(())
    }

    /// Reject a contact request from the given agent.
    /// This creates a RejectContactRequest operation in the device group topic.
    /// Contact requests made before this rejection will be filtered out.
    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    pub async fn reject_contact_request(&self, agent_id: AgentId) -> Result<(), Error> {
        tracing::debug!("rejecting contact request from: {:?}", agent_id);

        self.publish(
            self.device_group_topic(),
            Payload::DeviceGroup(DeviceGroupPayload::RejectContactRequest(agent_id)),
            Some(&format!("reject_contact_request({:?})", agent_id.aliased())),
        )
        .await
        .map_err(|e| Error::AuthorOperation(e.to_string()))?;

        Ok(())
    }

    /// Block a contact. While blocked, all operations authored by the contact's
    /// devices are invalidated by the projection layer (except those needed to
    /// maintain group chats), so their messages never reach us.
    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    pub async fn block_contact(&self, agent_id: AgentId) -> Result<(), Error> {
        tracing::debug!("blocking contact: {:?}", agent_id.aliased());

        self.publish(
            self.device_group_topic(),
            Payload::DeviceGroup(DeviceGroupPayload::BlockAgent(agent_id)),
            Some(&format!("block_contact({:?})", agent_id.aliased())),
        )
        .await
        .map_err(|e| Error::AuthorOperation(e.to_string()))?;

        for device_id in self
            .projection
            .lookup_devices_by_agent_id(agent_id)
            .await
            .map_err(|e| Error::AuthorOperation(e.to_string()))?
        {
            if let Some(direct_chat_id) = self
                .projection
                .accepted_direct_chat(device_id)
                .await
                .map_err(|e| Error::AuthorOperation(e.to_string()))?
            {
                self.online_peers.leave(*direct_chat_id).await;
            }
            self.online_peers.forget(device_id);
        }

        Ok(())
    }

    /// Unblock a previously blocked contact, allowing their operations to be
    /// processed again.
    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    pub async fn unblock_contact(&self, agent_id: AgentId) -> Result<(), Error> {
        tracing::debug!("unblocking contact: {:?}", agent_id.aliased());

        self.publish(
            self.device_group_topic(),
            Payload::DeviceGroup(DeviceGroupPayload::UnblockAgent(agent_id)),
            Some(&format!("unblock_contact({:?})", agent_id.aliased())),
        )
        .await
        .map_err(|e| Error::AuthorOperation(e.to_string()))?;

        let is_contact = self
            .accepted_contact_agent_ids()
            .await
            .map_err(|e| Error::AuthorOperation(e.to_string()))?
            .contains(&agent_id);
        if is_contact {
            for device_id in self
                .projection
                .lookup_devices_by_agent_id(agent_id)
                .await
                .map_err(|e| Error::AuthorOperation(e.to_string()))?
            {
                if let Some(direct_chat_id) = self
                    .projection
                    .accepted_direct_chat(device_id)
                    .await
                    .map_err(|e| Error::AuthorOperation(e.to_string()))?
                {
                    self.join_presence(direct_chat_id)
                        .await
                        .map_err(|e| Error::InitializeTopic(e.to_string()))?;
                }
            }
            // Profile updates skipped them while they were blocked.
            let direct_chat = self
                .accepted_contacts()
                .await
                .map_err(|e| Error::AuthorOperation(e.to_string()))?
                .get(&agent_id)
                .copied();
            if let Some(chat_id) = direct_chat {
                self.publish_my_profile_to(chat_id)
                    .await
                    .map_err(|e| Error::AuthorOperation(e.to_string()))?;
            }
        }

        Ok(())
    }

    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    pub async fn remove_contact(&self, _chat_actor_id: ActorId) -> anyhow::Result<()> {
        // TODO: shutdown inbox task, etc.
        todo!("add tombstone to contacts list");
    }

    /// Mark messages as read by storing a ReadMessages operation in the device group topic.
    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.device_id().aliased())))]
    pub async fn mark_messages_read(
        &self,
        chat_id: ChatId,
        message_hashes: Vec<Hash>,
    ) -> Result<(), Error> {
        use crate::payload::ReadMessagesPayload;

        let chat_id = self
            .current_chat_id(chat_id)
            .await
            .map_err(|e| Error::AuthorOperation(e.to_string()))?;
        let mut messages = Vec::with_capacity(message_hashes.len());
        for hash in message_hashes {
            let reference = self
                .recorded_op_reference(chat_id.into(), hash)
                .await
                .map_err(|e| Error::AuthorOperation(e.to_string()))?;
            messages.extend(reference);
        }
        let chat = self
            .projection
            .chat_ref(chat_id)
            .await
            .map_err(|e| Error::AuthorOperation(e.to_string()))?;

        self.publish(
            self.device_group_topic(),
            Payload::DeviceGroup(DeviceGroupPayload::ReadMessages(ReadMessagesPayload {
                chat,
                messages,
            })),
            Some(&format!("mark_messages_read({:?})", chat_id.aliased())),
        )
        .await
        .map_err(|e| Error::AuthorOperation(e.to_string()))?;

        Ok(())
    }

    /// Re-run stored-topic initialization so the app catches up on operations
    /// another process (the iOS push extension) wrote into the shared store
    /// while the app was running: it subscribes to any newly-stored topics,
    /// replaying their operations from the app's own un-advanced cursor, and
    /// imports the operations the extension recorded as processed.
    pub async fn resync(&self) -> anyhow::Result<()> {
        self.initialize_stored_topics().await
    }

    /// Import the operations the push extension processed and recorded, so
    /// this node processes them too. They are in the shared store already, so
    /// nothing else delivers them to it; importing processes them regardless,
    /// and acknowledging one below this node's cursor is a no-op. A freshly
    /// opened stream replays the ones above the cursor as well, which is
    /// harmless: processing an operation twice is idempotent.
    async fn import_extension_processed_operations(&self) -> anyhow::Result<()> {
        if !self.config.import_recorded_operations {
            return Ok(());
        }
        let mut by_topic: HashMap<TopicId, Vec<Operation>> = HashMap::new();
        for (hash, topic) in self.local_store.extension_processed_operations().await? {
            // Without a body there is nothing left for the app layer to see.
            let readable = self
                .op_store
                .get_operation(&hash)
                .await?
                .is_some_and(|operation| matches!(operation.body, Ok(Some(_))));
            match self.op_store.get_stored_operation(&hash).await? {
                Some(operation) if readable => by_topic.entry(topic).or_default().push(operation),
                _ => {
                    if let Err(err) = self
                        .local_store
                        .forget_extension_processed_operation(&hash)
                        .await
                    {
                        tracing::warn!(
                            ?err,
                            "failed to forget an operation the push extension recorded"
                        );
                    }
                }
            }
        }
        let mut failures = 0usize;
        for (topic, mut operations) in by_topic {
            operations
                .sort_by_key(|op| (DeviceId::from(op.header.verifying_key), op.header.seq_num));
            // The race e2e spec matches on this line.
            tracing::info!(topic = ?topic.aliased(), count = operations.len(), "importing operations the push extension processed");
            if let Err(err) = self
                .import_stream(topic, Box::pin(futures::stream::iter(operations)))
                .await
            {
                error!(topic = ?topic.aliased(), ?err, "failed to import the operations the push extension processed");
                failures += 1;
            }
        }
        if failures > 0 {
            anyhow::bail!("{failures} topic(s) failed to import");
        }
        Ok(())
    }

    async fn chat_topics(&self) -> anyhow::Result<Vec<ChatId>> {
        let mut chat_ids = self.projection.get_group_chat_ids().await?;
        for agent_id in self.accepted_contact_agent_ids().await? {
            for device_id in self.projection.lookup_devices_by_agent_id(agent_id).await? {
                if !self.projection.is_author_blocked(&device_id).await? {
                    chat_ids.extend(self.projection.accepted_direct_chat(device_id).await?);
                }
            }
        }
        Ok(chat_ids)
    }

    /// Initialize all stored topics.
    ///
    /// Failures loading the topic lists from `local_store` are propagated,
    /// causing the caller to retry the whole call. Once the lists are loaded,
    /// per-topic failures in the loops are logged and skipped so one bad topic
    /// does not starve the rest; the function returns an error at the end if
    /// any of those loops failed, so the deferred init retry path will re-run
    /// it.
    async fn initialize_stored_topics(&self) -> anyhow::Result<()> {
        let mut failures = 0usize;

        let subscribed_spaces = self.local_store.subscribed_spaces().await?;
        let advertised_inbox_topics = self.local_store.get_advertised_inbox_topics().await?;
        for topic in advertised_inbox_topics.iter() {
            if let Err(err) = self
                .initialize_stream(
                    *topic
                        .topic
                        .clone()
                        .alias_named(&format!("inbox({:?})", self.device_id().aliased())),
                )
                .await
            {
                error!(topic = ?topic.topic.aliased(), ?err, "failed to initialize advertised inbox topic");
                failures += 1;
            }
        }

        let reply_inbox_topics = self
            .local_store
            .get_reply_inbox_topics_with_author()
            .await?;
        for (topic, peer_device) in reply_inbox_topics.iter() {
            if let Err(err) = self
                .initialize_stream(*topic.topic.clone().alias_named(&format!(
                    "reply_inbox({:?},peer={})",
                    self.device_id().aliased(),
                    &hex::encode(&peer_device.as_bytes()[..4])
                )))
                .await
            {
                error!(topic = ?topic.topic.aliased(), ?err, "failed to initialize reply inbox topic");
                failures += 1;
            }
        }

        self.local_store
            .prune_expired_requested_inbox_topics()
            .await?;
        for (topic, owner) in self
            .local_store
            .get_requested_inbox_topics_with_owner()
            .await?
        {
            if let Err(err) = self
                .initialize_stream(*topic.topic.clone().alias_named(&format!(
                    "requested_inbox(peer={})",
                    &hex::encode(&owner.as_bytes()[..4])
                )))
                .await
            {
                error!(topic = ?topic.topic.aliased(), ?err, "failed to initialize requested inbox topic");
                failures += 1;
            }
        }

        self.local_store
            .prune_expired_accepted_inbox_topics()
            .await?;
        for (topic, requester) in self
            .local_store
            .get_accepted_inbox_topics_with_requester()
            .await?
        {
            if let Err(err) = self
                .initialize_stream(*topic.topic.clone().alias_named(&format!(
                    "accepted_inbox(peer={})",
                    &hex::encode(&requester.as_bytes()[..4])
                )))
                .await
            {
                error!(topic = ?topic.topic.aliased(), ?err, "failed to initialize accepted inbox topic");
                failures += 1;
            }
        }

        for topic in subscribed_spaces.iter() {
            if let Err(err) = self.initialize_space(*topic).await {
                error!(topic = ?topic.aliased(), ?err, "failed to initialize subscribed space");
                failures += 1;
            }
        }

        for peer in self.projection.accepted_direct_chat_peers().await? {
            self.spawn_complete_accepted_request(peer).await?;
        }
        // Crossed requests we were to answer, and did not get to.
        for peer in self.projection.unaccepted_request_peers().await? {
            self.answer_crossed_requests_with(peer).await?;
        }
        for peer in self.projection.preaccept_peers().await? {
            self.spawn_preaccept_replay(peer);
        }

        // Chats we were admitted to without getting to push our profile.
        match self.profile_chats().await {
            Ok(chat_ids) => {
                for chat_id in chat_ids {
                    self.spawn_missing_profile_push(chat_id);
                }
            }
            Err(err) => {
                error!(?err, "failed to look up the chats my profile goes to");
                failures += 1;
            }
        }

        match self.chat_topics().await {
            Ok(chat_ids) => {
                for chat_id in chat_ids {
                    if let Err(err) = self.join_presence(chat_id).await {
                        error!(chat_id = ?chat_id.aliased(), ?err, "failed to join presence");
                        failures += 1;
                    }
                }
            }
            Err(err) => {
                error!(?err, "failed to look up the chat topics");
                failures += 1;
            }
        }

        // The device group is a space we own: created on this node's first
        // startup (with this device as its only member, for now) and rejoined
        // on every one, so publishes into it always find it subscribed.
        if let Err(err) = self
            .register_and_join_space(self.device_group_topic(), SpaceType::DeviceGroup)
            .await
        {
            error!(?err, "failed to initialize the device group space");
            failures += 1;
        }

        self.import_extension_processed_operations().await?;

        if failures > 0 {
            anyhow::bail!("{failures} topic(s) failed to initialize");
        }
        Ok(())
    }

    pub async fn store_media(
        &self,
        topic: TopicId,
        operation_hash: p2panda::Hash,
        media: OutgoingMedia,
    ) -> anyhow::Result<MediaBundle> {
        let mut items = vec![];
        match media {
            OutgoingMedia::Photos { photos } => {
                for photo in &photos {
                    ensure_blob_size(photo.data.len() as u64, &photo.name)?;
                }
                for photo in photos {
                    let size = photo.data.len() as u64;
                    let (group_secret_id, nonce, ciphertext) =
                        self.encrypt_blob(topic, photo.data.into_inner()).await?;
                    let hash = self
                        .require_blob_sync()?
                        .store_blob(topic, self.device_id(), operation_hash, ciphertext)
                        .await?;
                    items.push(MediaMetadata::Photo {
                        name: photo.name.into(),
                        mime_type: photo.mime_type,
                        size,
                        width: photo.width,
                        height: photo.height,
                        hash,
                        group_secret_id,
                        nonce,
                    });
                }
            }
            OutgoingMedia::File { file } => {
                let size = file.data.len() as u64;
                ensure_blob_size(size, &file.name)?;
                let (group_secret_id, nonce, ciphertext) =
                    self.encrypt_blob(topic, file.data.into_inner()).await?;
                let hash = self
                    .require_blob_sync()?
                    .store_blob(topic, self.device_id(), operation_hash, ciphertext)
                    .await?;
                items.push(MediaMetadata::File {
                    name: file.name.into(),
                    mime_type: file.mime_type,
                    size,
                    hash,
                    group_secret_id,
                    nonce,
                });
            }
            OutgoingMedia::VoiceNote { voice_note } => {
                let size = voice_note.data.len() as u64;
                ensure_blob_size(size, "voice note")?;

                let (group_secret_id, nonce, ciphertext) = self
                    .encrypt_blob(topic, voice_note.data.into_inner())
                    .await?;
                let hash = self
                    .require_blob_sync()?
                    .store_blob(topic, self.device_id(), operation_hash, ciphertext)
                    .await?;
                items.push(MediaMetadata::VoiceNote {
                    mime_type: voice_note.mime_type,
                    size,
                    duration_ms: voice_note.duration_ms,
                    waveform: voice_note.waveform,
                    hash,
                    group_secret_id,
                    nonce,
                });
            }
        }
        self.blob_decrypt_index.insert_blobs(topic, &items);
        // The store batches writes for up to 500 ms: without this commit, a kill right
        // after sending keeps the message but loses its media.
        self.require_blob_sync()?.blobs.store().sync_db().await?;
        Ok(MediaBundle::from(items))
    }

    /// Encrypt a media blob towards the chat space on `topic`, under the space's current
    /// group secret.
    ///
    /// Waits up to [`BLOB_ENCRYPT_WAIT`] for the space's encryption state to become
    /// established (a freshly accepted contact or joined group may not have been welcomed
    /// yet), then fails the send.
    async fn encrypt_blob(
        &self,
        topic: TopicId,
        data: Vec<u8>,
    ) -> anyhow::Result<(GroupSecretId, XAeadNonce, Vec<u8>)> {
        let space = self.streams.space(topic).await?;
        let data = Arc::new(data);
        let deadline = std::time::Instant::now() + BLOB_ENCRYPT_WAIT;
        loop {
            let data = data.clone();
            let result = space
                .run(move |space| async move {
                    space
                        .with_secrets(|secrets| secrets.encrypt_aux(BLOB_AUX_INFO, &data))
                        .await
                        .map_err(anyhow::Error::from)
                })
                .await??;
            match result {
                Ok(encrypted) => return Ok(encrypted),
                Err(SecretsError::NotEstablished) if std::time::Instant::now() < deadline => {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
                Err(err) => {
                    return Err(anyhow::Error::from(err)
                        .context("failed to encrypt media towards the chat space"));
                }
            }
        }
    }

    /// Load the raw bytes of a single blob by its hash from the local blob store.
    ///
    /// With `timeout: Some(d)` the call triggers an immediate on-demand download
    /// (rather than waiting for the background fetch loop's next pass, which can
    /// be up to a minute away) and polls the local store until the blob is
    /// present or `d` elapses. This is what makes a user-driven retry actually
    /// re-attempt the fetch. `None` reads once and errors immediately if the
    /// blob is absent.
    ///
    /// Used by the `irohblob://` URI scheme handler to serve media to the webview.
    pub async fn load_blob(
        &self,
        hash: &str,
        timeout: Option<std::time::Duration>,
    ) -> anyhow::Result<Vec<u8>> {
        let hash: iroh_blobs::Hash = hash.parse()?;
        let blob_sync = self.require_blob_sync()?;
        let Some(timeout) = timeout else {
            let ciphertext = blob_sync.blobs.get_bytes(hash).await?;
            return self.decrypt_blob(hash, ciphertext, None).await;
        };

        if !blob_sync.blobs.has(hash).await.unwrap_or(false) {
            // Kick the download in the background so the poll below can still
            // observe the blob arriving via any path (this fetch, the
            // background loop, or a mailbox relay) rather than blocking on one.
            let blob_sync = blob_sync.clone();
            tokio::spawn(async move {
                blob_sync.fetch_now(hash, timeout).await;
            });
        }

        let deadline = std::time::Instant::now() + timeout;
        loop {
            if blob_sync.blobs.has(hash).await.unwrap_or(false) {
                let ciphertext = blob_sync.blobs.get_bytes(hash).await?;
                return self.decrypt_blob(hash, ciphertext, Some(deadline)).await;
            }
            if std::time::Instant::now() >= deadline {
                anyhow::bail!("blob {hash} not available after {timeout:?}");
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
    }

    /// Decrypt a media blob with the space secret pinned in its message metadata.
    ///
    /// Fails for a blob no readable message names: nothing says how to decrypt it. An unknown
    /// secret id means the space's key agreement hasn't caught up with the message yet, so
    /// with a `deadline` the decrypt is retried until then; failure to decrypt with a known
    /// secret is permanent.
    async fn decrypt_blob(
        &self,
        hash: iroh_blobs::Hash,
        ciphertext: bytes::Bytes,
        deadline: Option<std::time::Instant>,
    ) -> anyhow::Result<Vec<u8>> {
        let info = self
            .blob_decrypt_index
            .get(&hash)
            .with_context(|| format!("no readable message names blob {hash}"))?;
        let space = self.streams.space(info.topic).await?;
        loop {
            let ciphertext = ciphertext.clone();
            let result = space
                .run(move |space| async move {
                    space
                        .with_secrets(|secrets| {
                            secrets.decrypt_aux(
                                info.group_secret_id,
                                BLOB_AUX_INFO,
                                info.nonce,
                                &ciphertext,
                            )
                        })
                        .await
                        .map_err(anyhow::Error::from)
                })
                .await??;
            match result {
                Ok(plaintext) => return Ok(plaintext),
                Err(err @ SecretsError::UnknownSecret(_))
                    if deadline.is_some_and(|d| std::time::Instant::now() < d) =>
                {
                    tracing::debug!(%hash, %err, "waiting for space secret to decrypt blob");
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
                Err(err) => {
                    return Err(
                        anyhow::Error::from(err).context(format!("failed to decrypt blob {hash}"))
                    );
                }
            }
        }
    }

    pub async fn load_media(&self, meta: Vec<MediaMetadata>) -> anyhow::Result<OutgoingMedia> {
        let mut items = vec![];
        for item in meta {
            let ciphertext = self
                .require_blob_sync()?
                .blobs
                .get_bytes(item.hash())
                .await
                .context(format!("failed to load blob: {item:?}"))?;
            let data = self.decrypt_blob(item.hash(), ciphertext, None).await?;
            items.push((item, data));
        }

        // A voice note or a file is always a single-item bundle; photos may be many.
        if items.len() == 1
            && matches!(
                items[0].0,
                MediaMetadata::VoiceNote { .. } | MediaMetadata::File { .. }
            )
        {
            let (item, data) = items.pop().unwrap();
            let outgoing_media = match item {
                MediaMetadata::VoiceNote {
                    mime_type,
                    duration_ms,
                    waveform,
                    ..
                } => Ok(OutgoingMedia::VoiceNote {
                    voice_note: crate::chat::OutgoingVoiceNote {
                        data: data.to_vec().into(),
                        mime_type,
                        duration_ms,
                        waveform,
                    },
                }),
                MediaMetadata::File {
                    name, mime_type, ..
                } => Ok(OutgoingMedia::File {
                    file: OutgoingFile {
                        data: data.to_vec().into(),
                        name,
                        mime_type,
                    },
                }),
                MediaMetadata::Photo { .. } => unreachable!(),
            };
            return outgoing_media;
        }

        let photos = items
            .into_iter()
            .map(|(item, data)| match item {
                MediaMetadata::Photo {
                    name,
                    mime_type,
                    width,
                    height,
                    ..
                } => Ok(crate::chat::OutgoingPhoto {
                    data: data.to_vec().into(),
                    name,
                    mime_type,
                    width,
                    height,
                }),
                other => Err(anyhow::anyhow!(
                    "unsupported media combination in a single message: {other:?}"
                )),
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        Ok(OutgoingMedia::Photos { photos })
    }
}

/// [`mailbox_client::BlobReader`] backed by the node's blob store.
struct NodeBlobReader {
    blob_sync: Option<BlobSync>,
}

#[async_trait::async_trait]
impl mailbox_client::BlobReader for NodeBlobReader {
    async fn read_blob(&self, hash: iroh_blobs::Hash) -> anyhow::Result<bytes::Bytes> {
        let blob_sync = self
            .blob_sync
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("blob sync disabled"))?;
        Ok(blob_sync.blobs.get_bytes(hash).await?)
    }

    async fn has_blob(&self, hash: iroh_blobs::Hash) -> bool {
        match &self.blob_sync {
            Some(blob_sync) => blob_sync.blobs.has(hash).await.unwrap_or(false),
            None => false,
        }
    }
}

#[cfg(test)]
mod config_validation_tests {
    use crate::NodeConfig;
    use crate::node::Node;

    async fn init_result(config: NodeConfig) -> anyhow::Result<Node> {
        let dir = tempfile::tempdir().unwrap();
        Node::new(dir.path().into(), config, None, None).await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn init_rejects_no_p2p_with_relay() {
        let mut config = NodeConfig::testing();
        config.enable_p2p = false;
        config.use_relay = true;
        assert!(init_result(config).await.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn init_rejects_no_p2p_with_mdns() {
        use p2panda::network::MdnsDiscoveryMode;
        let mut config = NodeConfig::testing();
        config.enable_p2p = false;
        config.mdns_mode = MdnsDiscoveryMode::Active;
        assert!(init_result(config).await.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn init_accepts_consistent_no_p2p_config() {
        assert!(init_result(NodeConfig::testing().no_p2p()).await.is_ok());
    }
}

#[cfg(test)]
mod blob_load_tests {
    use crate::testing::*;
    use crate::*;
    use std::time::Duration;

    /// Alice sends bobbi a photo. Gives both, the photo's bytes and its blob hash.
    async fn sent_photo() -> (TestNode, TestNode, Vec<u8>, iroh_blobs::Hash) {
        let mailbox = TestMailbox::from_env();
        let alice = TestNode::new(NodeConfig::testing(), "alice")
            .await
            .add_mailbox(&mailbox)
            .await;
        let bobbi = TestNode::new(NodeConfig::testing(), "bobbi")
            .await
            .add_mailbox(&mailbox)
            .await;
        alice
            .behavior()
            .initiate_and_establish_contact(&bobbi)
            .await
            .unwrap();
        let chat = alice.direct_chat_with(&bobbi).await;

        let bytes = rand::random::<[u8; 1024]>().to_vec();
        let photo = OutgoingMedia::Photos {
            photos: vec![OutgoingPhoto {
                data: bytes.clone().into(),
                name: "pic.png".into(),
                mime_type: "image/png".into(),
                width: 640,
                height: 480,
            }],
        };
        alice
            .send_message(chat, "look at this", Some(photo), None)
            .await
            .unwrap();
        let hash = alice
            .get_messages(chat)
            .await
            .unwrap()
            .into_iter()
            .find_map(|m| m.content.media().cloned())
            .expect("the sent message has media")
            .first()
            .expect("one media item")
            .hash();

        PollConfig::default()
            .wait_for(|| async {
                let received = bobbi
                    .get_messages(chat)
                    .await
                    .unwrap()
                    .iter()
                    .any(|m| m.content.media().is_some());
                received.then_some(()).ok_or("photo message not received")
            })
            .await
            .unwrap();
        (alice, bobbi, bytes, hash)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn load_blob_present_returns_bytes_without_timeout() {
        let (alice, _bobbi, bytes, hash) = sent_photo().await;

        let got = alice.load_blob(&hash.to_string(), None).await.unwrap();
        assert_eq!(got, bytes);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn load_blob_missing_without_timeout_errors_immediately() {
        let node = TestNode::new(NodeConfig::testing(), "alice").await;
        let missing = iroh_blobs::Hash::new(b"missing-without-timeout").to_string();

        let err = node.load_blob(&missing, None).await;
        assert!(err.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn load_blob_missing_with_timeout_errors_after_deadline() {
        let node = TestNode::new(NodeConfig::testing(), "alice").await;
        let missing = iroh_blobs::Hash::new(b"missing-with-timeout").to_string();

        let start = std::time::Instant::now();
        let err = node
            .load_blob(&missing, Some(Duration::from_millis(400)))
            .await;
        assert!(err.is_err());
        assert!(start.elapsed() >= Duration::from_millis(400));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn load_blob_with_timeout_fetches_a_received_photo() {
        let (_alice, bobbi, bytes, hash) = sent_photo().await;

        let got = bobbi
            .load_blob(&hash.to_string(), Some(Duration::from_secs(30)))
            .await
            .unwrap();
        assert_eq!(got, bytes);
    }
}

#[cfg(test)]
mod forged_contact_request_tests {
    use crate::contact::InboxTopic;
    use crate::testing::*;
    use crate::*;

    /// Mallory, another scanner of Alice's shared code, publishes a later
    /// request claiming Bobbi's agent id. Accepting Bobbi must still answer
    /// Bobbi's own request, not the forged one.
    #[tokio::test(flavor = "multi_thread")]
    async fn accepting_answers_the_requesting_device_not_a_forger() {
        let config = NodeConfig::testing().random_network_id();
        let alice = TestNode::new(config.clone(), "alice").await;
        let bobbi = TestNode::new(config.clone(), "bobbi").await;
        let mallory = TestNode::new(config, "mallory").await;
        let bobbi_device_id = bobbi.device_id();
        let mallory_device_id = mallory.device_id();
        introduce_peers([&alice, &bobbi, &mallory]).await.unwrap();

        let qr = alice.create_add_contact_qr_code().await.unwrap();
        bobbi.add_contact(qr.clone()).await.unwrap();
        PollConfig::default()
            .wait_for(|| async {
                match alice.lookup_contact(bobbi_device_id).await.unwrap() {
                    Some(_) => Ok(()),
                    None => Err("alice hasn't received bobbi's request yet"),
                }
            })
            .await
            .unwrap();

        mallory.add_contact(qr.clone()).await.unwrap();
        let alice_inbox =
            InboxTopic::from_nonce(&qr.device_pubkey, &qr.inbox_nonce, chrono::Utc::now());
        mallory
            .publish_contact_exchange(
                alice_inbox.topic,
                mallory
                    .sealed_payload(
                        alice_inbox.topic,
                        qr.device_pubkey,
                        &InboxPlaintext::ContactRequest {
                            profile: mallory.my_profile().await.unwrap().unwrap(),
                            keybundle: mallory.keybundle().await.unwrap(),
                            agent_id: bobbi.agent_id(),
                            reply_topic: Topic::inbox(),
                            expires_at: u64::MAX,
                        },
                    )
                    .unwrap(),
            )
            .await
            .unwrap();
        PollConfig::default()
            .wait_for(|| async {
                match alice.lookup_contact(mallory_device_id).await.unwrap() {
                    Some(_) => Ok(()),
                    None => Err("alice hasn't received mallory's forged request yet"),
                }
            })
            .await
            .unwrap();

        alice.accept_contact(bobbi.agent_id()).await.unwrap();
        PollConfig::seconds(20)
            .wait_for(|| async {
                match bobbi
                    .get_contacts()
                    .await
                    .unwrap()
                    .contains(&alice.agent_id())
                {
                    true => Ok(()),
                    false => Err("alice's acceptance never reached bobbi"),
                }
            })
            .await
            .unwrap();
    }

    /// Mallory, a scanner of Alice's shared code, names Alice's own advertised
    /// inbox as the reply topic. Accepting Mallory must leave that inbox
    /// advertised, or every other scanner's request on it is dropped.
    #[tokio::test(flavor = "multi_thread")]
    async fn accepting_keeps_our_inbox_named_as_reply_topic() {
        let config = NodeConfig::testing().random_network_id();
        let alice = TestNode::new(config.clone(), "alice").await;
        let mallory = TestNode::new(config, "mallory").await;
        let mallory_device_id = mallory.device_id();
        introduce_peers([&alice, &mallory]).await.unwrap();

        let qr = alice.create_add_contact_qr_code().await.unwrap();
        let alice_inbox =
            InboxTopic::from_nonce(&qr.device_pubkey, &qr.inbox_nonce, chrono::Utc::now());
        mallory.initialize_stream(*alice_inbox.topic).await.unwrap();
        mallory
            .publish_contact_exchange(
                alice_inbox.topic,
                mallory
                    .sealed_payload(
                        alice_inbox.topic,
                        qr.device_pubkey,
                        &InboxPlaintext::ContactRequest {
                            profile: mallory.my_profile().await.unwrap().unwrap(),
                            keybundle: mallory.keybundle().await.unwrap(),
                            agent_id: mallory.agent_id(),
                            reply_topic: alice_inbox.topic,
                            expires_at: u64::MAX,
                        },
                    )
                    .unwrap(),
            )
            .await
            .unwrap();
        PollConfig::seconds(20)
            .wait_for(|| async {
                match alice.lookup_contact(mallory_device_id).await.unwrap() {
                    Some(_) => Ok(()),
                    None => Err("alice hasn't received mallory's request yet"),
                }
            })
            .await
            .unwrap();

        alice.accept_contact(mallory.agent_id()).await.unwrap();

        let advertised = alice
            .local_store
            .get_advertised_inbox_topics()
            .await
            .unwrap();
        assert!(
            advertised
                .iter()
                .any(|inbox| inbox.topic == alice_inbox.topic)
        );
    }
}

fn chat_op(
    referenced: &HashMap<OpReference, Hash>,
    header: &Header,
    payload: ChatPayload,
) -> Option<ChatOp> {
    Some(ChatOp {
        author: DeviceId::from(header.verifying_key),
        timestamp: header.extensions.timestamp().into(),
        seq_num: header.seq_num,
        kind: chat_op_kind(referenced, payload)?,
    })
}

/// The facts validation needs about a chat payload, with the operations it
/// refers to resolved through `referenced`. `None` for an edit or delete whose
/// target we don't know: it can't be valid.
fn chat_op_kind(
    referenced: &HashMap<OpReference, Hash>,
    payload: ChatPayload,
) -> Option<ChatOpKind> {
    Some(match payload {
        ChatPayload::Message(m) => ChatOpKind::Message {
            reply: m.reply().and_then(|target| referenced.get(target).copied()),
        },
        ChatPayload::EditMessage { target, .. } => ChatOpKind::Edit(*referenced.get(&target)?),
        ChatPayload::DeleteMessage { targets } => ChatOpKind::Delete(
            targets
                .iter()
                .map(|target| referenced.get(target).copied())
                .collect::<Option<_>>()?,
        ),
        _ => ChatOpKind::Other,
    })
}

fn space_group_id(topic: TopicId) -> p2panda::spaces::GroupId {
    p2panda::spaces::space_group_id(p2panda::spaces::SpaceId::from(*topic.as_bytes()))
}

#[cfg(test)]
mod own_sealed_payload_tests {
    use crate::contact::InboxTopic;
    use crate::mailbox::MailboxOperation;
    use crate::testing::*;
    use crate::*;
    use mailbox_client::backends::mem::MemMailbox;

    async fn own_inbox_messages(
        node: &TestNode,
        topic: Topic<topic::kind::Inbox>,
    ) -> Vec<InboxPlaintext> {
        let log_id = crate::topic::contact_requests_log_id(*topic);
        let ops = node
            .op_store
            .get_log(&node.device_id(), &log_id, None)
            .await
            .unwrap();
        let mut messages = vec![];
        for op in ops {
            let Ok(Payload::Inbox(sealed)) = Payload::try_from_body(&op.body.unwrap().unwrap())
            else {
                panic!("not an inbox message");
            };
            messages.push(
                node.open_sealed_payload(*topic, node.device_id(), &sealed)
                    .unwrap(),
            );
        }
        messages
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn both_sides_open_the_inbox_messages_they_sent() {
        let mailbox = MemMailbox::<MailboxOperation>::new();
        let config = NodeConfig::testing().no_p2p().no_blob_sync();
        let alice = TestNode::new(config.clone(), "alice")
            .await
            .add_mailbox_client(mailbox.client())
            .await;
        let bobbi = TestNode::new(config, "bobbi")
            .await
            .add_mailbox_client(mailbox.client())
            .await;
        let bobbi_device_id = bobbi.device_id();

        let qr = alice.create_add_contact_qr_code().await.unwrap();
        bobbi.add_contact(qr.clone()).await.unwrap();
        let alice_inbox =
            InboxTopic::from_nonce(&qr.device_pubkey, &qr.inbox_nonce, chrono::Utc::now());
        let requests = own_inbox_messages(&bobbi, alice_inbox.topic).await;
        let [InboxPlaintext::ContactRequest { reply_topic, .. }] = requests.as_slice() else {
            panic!("bobbi should open exactly its own request, got {requests:?}");
        };

        PollConfig::default()
            .wait_for(|| async {
                match alice.lookup_contact(bobbi_device_id).await.unwrap() {
                    Some(_) => Ok(()),
                    None => Err("alice hasn't received bobbi's request yet"),
                }
            })
            .await
            .unwrap();
        alice.accept_contact(bobbi.agent_id()).await.unwrap();
        let accepts = own_inbox_messages(&alice, *reply_topic).await;
        assert!(
            matches!(
                accepts.as_slice(),
                [InboxPlaintext::ContactRequestAccept { .. }]
            ),
            "alice should open exactly its own accept, got {accepts:?}"
        );
    }
}
