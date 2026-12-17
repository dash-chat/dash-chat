use std::path::PathBuf;
#[cfg(mobile)]
use std::sync::Arc;

use dashchat_node::{Node, Notification, OpNotification, SystemNotification, TopicId};
use p2panda_core::{cbor::encode_cbor, Body};
use sqlite_gate::SqliteGate;
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc;

use crate::commands::logs::{simplify, SimplifiedOperation};
use crate::commands::messages::{self, MessageEvent};
use crate::node::node_context::{NodeContext, NodeRole};
use crate::node::node_slot;
use crate::node::FrontendTopic;
use crate::notifications::NotifiedOperationsStore;
use futures::StreamExt;

/// The app's handle onto the process-wide [`Node`] in [`node_slot`].
///
/// Tauri managed state cannot be removed or replaced once set, but the node
/// has to be torn down and rebuilt when p2p is switched on or off, all while the
/// managed `AppNodeManager` itself stays put. The
/// `Node` lives solely in `node_slot` — which also serializes build/teardown and
/// owns the generation counter — so this type holds no node state of its own.
#[derive(Clone)]
pub struct AppNodeManager {
    data_path: PathBuf,
    notification_tx: mpsc::Sender<dashchat_node::Notification>,
    /// App-lifetime record of already-notified operations, shared with the push
    /// extension via the app-group container.
    notified_operations_store: NotifiedOperationsStore,
    sqlite_gate: SqliteGate,
    /// Shared with every node build and with the local mailbox server: a hub
    /// outlives node rebuilds, so the registry must too.
    local_hub_registry: dashchat_utils::local_hub::LocalHubRegistry,
    /// Held only so that it runs for as long as the app does.
    #[cfg(mobile)]
    _push_notifications_token_registration:
        Arc<crate::notifications::push_notifications::RegisterPushNotificationsTokenTask>,
}

/// Well inside the ~30s iOS grants.
#[cfg(target_os = "ios")]
const SUSPEND_DEADLINE: std::time::Duration = std::time::Duration::from_secs(20);
#[cfg(target_os = "ios")]
const _: () = assert!(SUSPEND_DEADLINE.as_secs() > sqlite_gate::BUSY_TIMEOUT.as_secs());

impl AppNodeManager {
    /// Build the node and wrap it in the container.
    pub async fn spawn(app: &AppHandle, data_path: PathBuf) -> anyhow::Result<Self> {
        // The notification channel is owned here: the sender is reused across node
        // rebuilds, and the receiver drives the app-lifetime notification loop.
        // The node drops notifications once this is full and the frontend never
        // refetches them, so it has to be able to hold a whole catch-up's worth.
        let (notification_tx, notification_rx) = mpsc::channel(1_000);
        let sqlite_gate = SqliteGate::new();
        let notified_operations_store = NotifiedOperationsStore::open(
            &crate::filesystem::FileSystem::new(app)?.notified_operations_db_path(),
            &sqlite_gate,
        )
        .await?;
        // App-lifetime loop: it outlives node rebuilds, so it is started once here
        // and detached rather than tracked in a node's task set.
        tokio::spawn(notification_loop(app.clone(), notification_rx));
        tokio::spawn(hub_sync_loop(app.clone()));
        let app_node_manager = Self {
            data_path,
            notification_tx,
            notified_operations_store,
            sqlite_gate,
            local_hub_registry: Default::default(),
            #[cfg(mobile)]
            _push_notifications_token_registration: Arc::new(
                crate::notifications::push_notifications::RegisterPushNotificationsTokenTask::spawn(
                    app.clone(),
                )?,
            ),
        };
        node_slot::get_or_build_node(
            &app_node_manager.data_path,
            app_node_manager.app_context(app),
        )
        .await?;
        Ok(app_node_manager)
    }

    /// Build the [`NodeContext`](crate::node::node_context::NodeContext) for the
    /// running app: full networking and notification channels enabled.
    fn app_context(&self, app: &AppHandle) -> NodeContext {
        NodeContext::for_app(
            app,
            self.notification_tx.clone(),
            self.sqlite_gate.clone(),
            self.local_hub_registry.clone(),
        )
    }

    /// The app-lifetime hub registry, for spawning the local mailbox server.
    pub(crate) fn local_hub_registry(&self) -> dashchat_utils::local_hub::LocalHubRegistry {
        self.local_hub_registry.clone()
    }

    /// Persist the peer-to-peer switch and rebuild the node in that mode; off,
    /// it syncs through mailboxes only. A no-op when the setting is unchanged.
    pub async fn set_p2p_enabled(&self, app: &AppHandle, enabled: bool) -> anyhow::Result<()> {
        if crate::settings::load_p2p_enabled(app) == enabled {
            return Ok(());
        }
        crate::settings::save_p2p_enabled(app, enabled);
        node_slot::clear().await;
        node_slot::get_or_build_node(&self.data_path, self.app_context(app)).await?;
        Ok(())
    }

    #[cfg(target_os = "ios")]
    pub async fn pause(&self) {
        if let Err(err) = self.sqlite_gate.suspend(SUSPEND_DEADLINE).await {
            log::warn!("Database writes still running at suspension: {err}");
        }
    }

    /// Also catches the node up on what changed while the app was suspended.
    #[cfg(target_os = "ios")]
    pub async fn resume(&self, app: &AppHandle) {
        self.sqlite_gate.resume();
        match node_slot::get_or_build_node(&self.data_path, self.app_context(app)).await {
            Ok(acquired) => acquired.node.resume().await,
            Err(err) => log::error!("Failed to build node on foreground: {err:?}"),
        }
    }

    /// Snapshot the live node, or a retryable "not ready" error while it is torn
    /// down or being built.
    /// Returns immediately — the frontend retry loop covers the resume window,
    /// so we deliberately do not wait here.
    ///
    /// Reports "not ready" unless the slot holds an `App`-role node — a
    /// push-built node in the slot isn't the app's to hand out.
    pub async fn get(&self) -> Result<Node, crate::error::Error> {
        node_slot::current_node_for_role(NodeRole::App)
            .await
            .ok_or(crate::error::Error::NodeNotReady)
    }

    /// The app-lifetime store of already-notified operations (cheap `Arc` clone).
    pub(crate) fn notified_operations_store(&self) -> NotifiedOperationsStore {
        self.notified_operations_store.clone()
    }
}

/// How the frontend names `topic`. Without a node, which only happens while
/// it is torn down or rebuilt, that is `topic` as it is.
async fn frontend_topic(node: Option<&Node>, topic: TopicId) -> anyhow::Result<FrontendTopic> {
    match node {
        Some(node) => FrontendTopic::of(node, topic).await,
        None => Ok(topic.into()),
    }
}

/// The operation as the frontend is told of it: in the topic as the frontend
/// names it.
async fn frontend_operation(
    node: Option<&Node>,
    notification: &OpNotification,
    body: Option<Body>,
) -> anyhow::Result<SimplifiedOperation> {
    let operation = simplify(
        node,
        notification.topic.into(),
        notification.header.hash(),
        notification.header.clone(),
        Ok(body),
        notification.reference.clone(),
    )?;
    Ok(operation.in_topic(frontend_topic(node, notification.topic.into()).await?))
}

fn emit_message_events(app_handle: &AppHandle, events: impl IntoIterator<Item = MessageEvent>) {
    for event in events {
        if let Err(err) = app_handle.emit("dashchat://system-event", &event) {
            log::error!("Failed to emit message event: {err:?}");
        }
    }
}

/// Tell the webview what reaches a hub, for as long as the app runs and
/// whichever node it runs on.
async fn hub_sync_loop(app_handle: AppHandle) {
    let mut events = std::pin::pin!(node_slot::node_stream_values(messages::of_hub_sync));
    while let Some(event) = events.next().await {
        emit_message_events(&app_handle, [event]);
    }
}

/// Forward node notifications to the webview (`p2panda://new-operation`) and show
/// system notifications. App-lifetime (tied to the notification channel), so it is
/// spawned once (detached) rather than tracked in a node's task set.
async fn notification_loop(
    app_handle: AppHandle,
    mut notification_rx: mpsc::Receiver<Notification>,
) {
    while let Some(notification) = notification_rx.recv().await {
        log::info!("Received notification: {:?}", notification);

        match notification {
            Notification::Op(n) => {
                let body = match n.payload.as_ref() {
                    Some(payload) => match encode_cbor(payload) {
                        Ok(bytes) => Some(Body::from_bytes(&bytes[..])),
                        Err(err) => {
                            log::error!("Failed to serialize payload: {err:?}");
                            continue;
                        }
                    },
                    None => None,
                };
                // While the node is torn down or rebuilt there is none to open an
                // inbox message with; every other operation is forwarded as is.
                let app_node = node_slot::current_node().await;
                let node = app_node.as_ref().map(|app_node| &app_node.node);
                let simplified_operation = match frontend_operation(node, &n, body).await {
                    Ok(o) => o,
                    Err(err) => {
                        log::error!("Failed to simplify operation: {err:?}");
                        continue;
                    }
                };

                if let Err(err) = app_handle.emit("p2panda://new-operation", simplified_operation) {
                    log::error!("Failed to emit operation: {err:?}");
                }

                if let Some(node) = node {
                    match messages::of_operation(node, &n).await {
                        Ok(event) => emit_message_events(&app_handle, event),
                        Err(err) => {
                            log::error!("Failed to tell what an operation changed: {err:?}")
                        }
                    }
                    match messages::of_reading(node, &n).await {
                        Ok(events) => emit_message_events(&app_handle, events),
                        Err(err) => log::error!("Failed to tell what was read: {err:?}"),
                    }
                }

                crate::notifications::show_sync_notification(&app_handle, &n).await;
            }
            Notification::System(n) => {
                if let Err(err) = app_handle.emit("dashchat://system-event", &n) {
                    log::error!("Failed to emit system event: {err:?}");
                }
                if let SystemNotification::MessageAcks { chat, acks } = &n {
                    let app_node = node_slot::current_node().await;
                    if let Some(app_node) = &app_node {
                        match messages::of_acks(&app_node.node, *chat, acks).await {
                            Ok(events) => emit_message_events(&app_handle, events),
                            Err(err) => log::error!("Failed to tell what was delivered: {err:?}"),
                        }
                    }
                }
                if let SystemNotification::Membership { topic, header } = n {
                    let op = OpNotification {
                        topic,
                        header,
                        payload: None,
                        reference: None,
                    };
                    crate::notifications::show_sync_notification(&app_handle, &op).await;
                }
            }
        }

        // Small delay between emissions to avoid overwhelming the WebKitGTK
        // event loop with rapid-fire events (which can freeze the webview).
        if cfg!(feature = "e2e-tests") {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
}
