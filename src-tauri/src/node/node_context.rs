use tauri::AppHandle;
use tokio::sync::mpsc;

/// The role a Node is playing in the current process.
///
/// Roles determine both the capabilities a Node is built with and whether a
/// Node built for one role can be reused to satisfy a request for another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum NodeRole {
    /// The main app is running with full networking and notification channels.
    App,
    /// A background task is running, possibly with reduced capabilities.
    BackgroundTask,
    /// A push notification is being handled in a limited time window, typically
    /// without P2P or blob sync.
    PushNotification,
    /// An iOS network extension is syncing with local hubs, for as long as the
    /// device is on their network.
    HubSync,
}

impl NodeRole {
    /// Whether peer-to-peer discovery and relay are enabled for this role.
    pub fn p2p_enabled(&self) -> bool {
        match self {
            Self::App => true,
            Self::BackgroundTask | Self::PushNotification | Self::HubSync => false,
        }
    }

    /// Whether blob (media) sync is enabled for this role.
    pub fn blob_sync_enabled(&self) -> bool {
        match self {
            Self::App => true,
            Self::BackgroundTask | Self::PushNotification | Self::HubSync => false,
        }
    }

    /// The prefix of this role's own stream cursors, for a node that runs next
    /// to the app's.
    fn extension_cursor_prefix(&self) -> Option<&'static str> {
        match self {
            Self::App | Self::BackgroundTask => None,
            Self::PushNotification => Some("nse"),
            Self::HubSync => Some("hub-sync"),
        }
    }

    /// Whether a Node built for this role can be used to satisfy a request for
    /// the `requested` role.
    pub fn can_be_used_for(&self, requested: Self) -> bool {
        if *self == requested {
            return true;
        }
        match (*self, requested) {
            // A full app Node can satisfy push handling.
            (Self::App, Self::PushNotification) => true,
            (Self::App, Self::BackgroundTask) => true,
            _ => false,
        }
    }
}

/// The p2p network e2e agents live on. An e2e build is given the run's
/// `E2E_NETWORK_ID` (64 hex characters), so test runs sharing a LAN, each
/// built with its own id, refuse each other's peers; a build without one gets
/// the id every such build shares.
fn e2e_network_id() -> [u8; 32] {
    match option_env!("E2E_NETWORK_ID") {
        Some(id) => {
            <[u8; 32] as hex::FromHex>::from_hex(id).expect("E2E_NETWORK_ID is 64 hex characters")
        }
        None => *b"dashchat end-to-end test network",
    }
}

/// The capabilities and wiring with which a Node is built.
///
/// A `NodeContext` describes what a Node is allowed to do and which external
/// channels it participates in. The concrete capabilities are determined by the
/// [`NodeRole`]; callers supply the role and any role-specific channels.
#[derive(Clone)]
pub struct NodeContext {
    /// The role this Node is playing.
    pub role: NodeRole,
    /// Channel for forwarding node notifications to the app (webview + system
    /// notifications). None when running outside the main app process.
    pub notification_tx: Option<mpsc::Sender<dashchat_node::Notification>>,
    /// The Tauri app handle; `None` in a push process, which runs without the
    /// app. Used to spawn app-lifetime tasks like local-mailbox mDNS discovery
    /// and to read the app's settings.
    pub app_handle: Option<AppHandle>,
    /// Only the app ever suspends it.
    pub sqlite_gate: sqlite_gate::SqliteGate,
    /// Carried into the node config so the push-authorization loop sees the
    /// same local-hub registry the app's mailbox server registers into.
    pub local_hub_registry: dashchat_utils::local_hub::LocalHubRegistry,
}

impl NodeContext {
    /// Context used when handling push-notifications in a limited time window with the app closed:
    /// no P2P, no blob sync, and no app-lifetime channels.
    #[cfg_attr(not(mobile), allow(dead_code))]
    pub fn for_push_notifications(
        notification_tx: Option<mpsc::Sender<dashchat_node::Notification>>,
    ) -> Self {
        Self {
            role: NodeRole::PushNotification,
            notification_tx,
            app_handle: None,
            sqlite_gate: Default::default(),
            local_hub_registry: Default::default(),
        }
    }

    /// Context used while an iOS network extension syncs with local hubs: like a
    /// push's, for as long as the device stays on the network.
    #[cfg(all(target_os = "ios", feature = "ios-hub-sync"))]
    pub fn for_hub_sync(notification_tx: mpsc::Sender<dashchat_node::Notification>) -> Self {
        Self {
            role: NodeRole::HubSync,
            ..Self::for_push_notifications(Some(notification_tx))
        }
    }

    /// Context used when a long-lived background service is keeping a Node alive
    /// without the main app running: no P2P, no blob sync, and no app-lifetime
    /// channels.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn for_background_task(app: &AppHandle) -> Self {
        Self {
            role: NodeRole::BackgroundTask,
            notification_tx: None,
            app_handle: Some(app.clone()),
            sqlite_gate: Default::default(),
            local_hub_registry: Default::default(),
        }
    }

    /// Context used when the app is running in the foreground (or resuming from
    /// background on iOS): full networking and notification channels enabled.
    pub fn for_app(
        app: &AppHandle,
        notification_tx: mpsc::Sender<dashchat_node::Notification>,
        sqlite_gate: sqlite_gate::SqliteGate,
        local_hub_registry: dashchat_utils::local_hub::LocalHubRegistry,
    ) -> Self {
        Self {
            role: NodeRole::App,
            notification_tx: Some(notification_tx),
            app_handle: Some(app.clone()),
            sqlite_gate,
            local_hub_registry,
        }
    }

    /// Whether local-mailbox mDNS discovery should be enabled for a Node built
    /// in this context.
    pub fn enable_mdns_mailbox(&self) -> bool {
        self.role == NodeRole::App && self.app_handle.is_some()
    }

    /// Whether the cloud-mailbox registration retry should run for a Node built
    /// in this context. Only the main app registers itself as a blob source; the
    /// push extension merely tracks the mailbox as a fetch source.
    pub fn enable_cloud_mailbox_registration(&self) -> bool {
        self.role == NodeRole::App
    }

    /// Whether a Node built for this context can be reused to satisfy a request
    /// for the `requested` context.
    pub fn is_compatible_with(&self, requested: &Self) -> bool {
        self.role.can_be_used_for(requested.role)
    }

    /// Whether a Node built in this context takes part in peer-to-peer
    /// connectivity: never for the push and background roles; for the app,
    /// whatever the persisted `p2p_enabled` setting says.
    fn p2p_enabled(&self) -> bool {
        self.role.p2p_enabled()
            && self
                .app_handle
                .as_ref()
                .is_none_or(crate::settings::load_p2p_enabled)
    }

    /// Build a [`dashchat_node::NodeConfig`] from this context.
    pub fn node_config(&self) -> dashchat_node::NodeConfig {
        let mut config = if cfg!(feature = "e2e-tests") {
            let mut config = dashchat_node::NodeConfig::default();
            // Distinct network id so e2e agents with mDNS discovery active can't
            // cross-talk with production/dev instances on the same LAN: every
            // ALPN is hashed with the network id, so foreign connections are
            // rejected at protocol negotiation.
            config.network_id = e2e_network_id();
            config
        } else {
            dashchat_node::NodeConfig::default()
        };

        // The push extension's short-lived background node only reads
        // operations to build notifications; it must not author any. Both
        // processes sign with the app's key, but an operation the extension
        // publishes into a topic the app already follows never passes through
        // the running app's processor — the store is shared, the streams are
        // not — so authoring is left to the app, which re-processes the
        // operations the extension recorded and performs the publishes itself.
        config.enable_message_acks = self.role == NodeRole::App;
        let extension_cursor_prefix = self.role.extension_cursor_prefix();
        config.read_only = extension_cursor_prefix.is_some();
        config.sqlite_gate = self.sqlite_gate.clone();
        config.local_hub_registry = self.local_hub_registry.clone();

        // The push extension shares the app's database. On p2panda's default
        // per-topic cursor, whichever process fetches an operation first stops
        // the other from ever seeing it, so an invite processed by the extension
        // never subscribes the running app to the new topic. A private cursor
        // prefix keeps the extension's cursors per-topic yet distinct from the
        // app's default cursors, so the app independently processes every
        // operation.
        config.stream_cursor_prefix = extension_cursor_prefix.map(str::to_string);
        // Only on iOS do the extension and the app run at the same time over
        // one store, so only there can the extension store an operation the
        // running app then never gets; elsewhere a background node runs only
        // while the app does not, and the app's replay at startup covers it.
        let shares_store_with_running_app = cfg!(target_os = "ios");
        config.record_processed_operations =
            extension_cursor_prefix.is_some() && shares_store_with_running_app;
        config.import_recorded_operations =
            self.role == NodeRole::App && shares_store_with_running_app;

        if !self.p2p_enabled() {
            config = config.no_p2p();
        }

        if !self.role.blob_sync_enabled() {
            config = config.no_blob_sync();
        }

        // The main app builds the node in Tauri setup; defer backlog replay to keep launch responsive.
        config.defer_stored_topics_initialization = self.role == NodeRole::App;

        config
    }
}

#[cfg(test)]
mod tests {
    use super::{NodeContext, NodeRole};

    fn app_context() -> NodeContext {
        NodeContext {
            role: NodeRole::App,
            notification_tx: None,
            app_handle: None,
            sqlite_gate: Default::default(),
            local_hub_registry: Default::default(),
        }
    }

    // With p2p and blob sync both off, nothing needs the iroh endpoint and
    // p2panda is spawned without one. The iOS push extension must not open a
    // second endpoint under the app's key: it takes over the app's relay
    // session and kills the running app's networking actors.
    #[test]
    fn the_push_extension_needs_no_iroh_endpoint() {
        let config = NodeContext::for_push_notifications(None).node_config();
        assert!(!config.enable_p2p);
        assert!(!config.enable_blob_sync);
        assert!(app_context().node_config().enable_blob_sync);
    }

    #[test]
    fn p2p_follows_the_role() {
        assert!(app_context().node_config().enable_p2p);
        assert!(
            !NodeContext::for_push_notifications(None)
                .node_config()
                .enable_p2p
        );
    }

    // Underpins the removal of the startup `node_slot::clear()`: because a
    // push-role node cannot satisfy an App request, `get_or_build_node(App)`
    // evicts a stale push node from the slot before building the app node, so
    // no separate startup teardown is needed.
    #[test]
    fn push_node_cannot_satisfy_app_request() {
        assert!(!NodeRole::PushNotification.can_be_used_for(NodeRole::App));
    }

    #[test]
    fn app_node_satisfies_push_and_app_requests() {
        assert!(NodeRole::App.can_be_used_for(NodeRole::App));
        assert!(NodeRole::App.can_be_used_for(NodeRole::PushNotification));
    }
}
