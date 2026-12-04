use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use async_rx::StreamExt as _;
use dashchat_node::Node;
use futures::{Stream, StreamExt};
use tokio::sync::{watch, Mutex};
use tokio_stream::wrappers::WatchStream;

use crate::node::app_node::AppNode;
use crate::node::node_context::{NodeContext, NodeRole};

/// The single Node owned by this process, together with the context it was
/// built for.
///
/// Reused across sequential push notifications, and also holds the main app
/// Node when the app is running.
static SLOT: Mutex<Option<AppNode>> = Mutex::const_new(None);

/// Serializes every slot mutation that must not interleave: node builds and
/// evictions ([`get_or_build_node`]) and teardown ([`clear`]). Holding it across
/// a build stops two pushes racing in the same extension process from opening two
/// SQLite pools on the same database; holding it across `clear` stops a
/// background teardown from racing an in-flight foreground build (which would
/// leave the caller believing it resumed a node that was just torn down).
/// Deliberately separate from `SLOT`: the cache lookup must never block behind an
/// in-flight build, or a slow `build_node` + mailbox handshake starves every
/// other push and they all miss iOS's ~30s budget.
static LIFECYCLE_LOCK: Mutex<()> = Mutex::const_new(());

/// Bumped on every swap of the node in [`SLOT`] (build, eviction, or teardown) so
/// long-lived per-node subscriptions can re-bind to the current node. A plain
/// counter, never the `Node`, so it can never keep a torn-down node alive.
static GENERATION: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::channel(0u64).0);

/// A receiver that fires whenever the slot's node is swapped.
pub(crate) fn subscribe_generation() -> watch::Receiver<u64> {
    GENERATION.subscribe()
}

fn bump_generation() {
    GENERATION.send_modify(|g| *g = g.wrapping_add(1));
}

/// The stream `make` builds on the app's node, switched to the next node after
/// every swap. While there is none it yields `None` once, so a torn-down node's
/// last value doesn't outlive it.
///
/// A stream that keeps the node it was built on keeps it until the swap, which
/// comes after the old node's teardown; that teardown closes the node's
/// resources itself, so a lingering clone delays nothing.
pub(crate) fn node_stream<S, F>(make: F) -> impl Stream<Item = Option<S::Item>> + Send + 'static
where
    F: Fn(Node) -> S + Send + 'static,
    S: Stream + Send + 'static,
    S::Item: Send,
{
    WatchStream::new(subscribe_generation())
        .then(|_| current_node_for_role(NodeRole::App))
        .map(move |node| match node {
            Some(node) => make(node).map(Some).left_stream(),
            None => futures::stream::once(futures::future::ready(None)).right_stream(),
        })
        .fuse()
        .switch()
}

/// [`node_stream`] without the no-node marker: while there is no node nothing
/// is emitted, so a subscriber keeps the last node's value through a swap
/// instead of seeing a gap until the new node catches up.
pub(crate) fn node_stream_values<S, F>(make: F) -> impl Stream<Item = S::Item> + Send + 'static
where
    F: Fn(Node) -> S + Send + 'static,
    S: Stream + Send + 'static,
    S::Item: Send,
{
    node_stream(make).filter_map(futures::future::ready)
}

pub(crate) async fn current_node() -> Option<AppNode> {
    SLOT.lock().await.clone()
}

/// The slot's Node, but only if its role can satisfy `role`. Side-effect free:
/// never builds, evicts, or registers anything, so it is safe on hot read paths
/// (e.g. per-command `AppNodeManager::get`).
pub(crate) async fn current_node_for_role(role: NodeRole) -> Option<Node> {
    let app_node = current_node().await?;
    app_node
        .context
        .role
        .can_be_used_for(role)
        .then_some(app_node.node)
}

/// The result of acquiring a Node from the slot.
pub struct AcquiredNode {
    /// The acquired Node.
    pub node: Node,
    #[cfg_attr(not(mobile), allow(dead_code))]
    pub http_client: Arc<mailbox_client::HttpClient>,
    /// Whether the Node was newly built for this request (as opposed to reused
    /// from the slot).
    pub is_new: bool,
}

/// Get a Node for handling a push notification.
///
/// Resolution order:
/// 1. The app's managed state (authoritative Node with notification channels).
///    When found, the cache is cleared since it's no longer needed.
/// 2. A previously cached Node with a compatible context.
/// 3. Build a new Node for the requested context and cache it.
#[cfg_attr(not(mobile), allow(dead_code))]
pub async fn get_node_for_push_notification(
    data_path: &PathBuf,
    context: NodeContext,
) -> anyhow::Result<AcquiredNode> {
    let acquired = get_or_build_node(data_path, context).await?;

    // A reused node read the stored topics when it was built, hours ago: topics
    // subscribed since then are absent from its mailbox subscriptions, so their
    // operations are never polled and their pushes degrade to the generic
    // notification. A freshly built node has just read them.
    if !acquired.is_new {
        if let Err(err) = acquired.node.resync().await {
            log::warn!("failed to resync stored topics in push extension: {err:?}");
        }
    }

    Ok(acquired)
}

/// Get a Node
///
/// Resolution order:
/// 1. A previously cached Node with a compatible context.
/// 2. Build a new Node for the requested context and cache it.
pub async fn get_or_build_node(
    data_path: &PathBuf,
    context: NodeContext,
) -> anyhow::Result<AcquiredNode> {
    // Fast path: return a cached node with a compatible context without
    // blocking on any in-flight build.
    if let Some(app_node) = current_node().await {
        if app_node.is_compatible_with(&context) {
            return Ok(AcquiredNode {
                node: app_node.node,
                http_client: app_node.http_client,
                is_new: false,
            });
        }
    }

    // Serialize the build (one SQLite pool per DB) — but never hold the cache
    // lock across it. A push that arrives mid-build waits here, then finds the
    // just-built node on this re-check instead of building a second one.
    let _lifecycle_guard = LIFECYCLE_LOCK.lock().await;
    if let Some(app_node) = current_node().await {
        if app_node.is_compatible_with(&context) {
            return Ok(AcquiredNode {
                node: app_node.node,
                http_client: app_node.http_client,
                is_new: false,
            });
        }
    }

    // A Node built for a different context is already in the slot. Evict and
    // shut it down before building the new one so two Nodes are never alive at
    // the same time in this process. The slot is left empty during shutdown and
    // build so a concurrent caller cannot observe a Node whose context disagrees
    // with its actual behavior.
    if let Some(old_app_node) = SLOT.lock().await.take() {
        old_app_node.teardown().await;
        bump_generation();
    }

    log::info!("No compatible node in the cache, building node from scratch.");
    #[cfg(unix)]
    crate::utils::raise_open_files_limit();

    // The node waits on this channel while it is full, and it only drains
    // while the push notifications server answers.
    #[cfg(mobile)]
    let (topic_subscribed_tx, topic_subscribed_rx) = tokio::sync::mpsc::channel(10_000);
    #[cfg(mobile)]
    let topic_subscribed_tx = Some(topic_subscribed_tx);
    #[cfg(not(mobile))]
    let topic_subscribed_tx = None;
    let node = Node::new(
        data_path.clone(),
        context.node_config(),
        context.notification_tx.clone(),
        topic_subscribed_tx,
    )
    .await?;

    #[cfg(mobile)]
    let app_node = AppNode::new(context, node.clone(), topic_subscribed_rx);
    #[cfg(not(mobile))]
    let app_node = AppNode::new(context, node.clone());
    let app_node = match app_node {
        Ok(app_node) => app_node,
        Err(err) => {
            // A dropped Node keeps its SQLite pools, and their file locks, open.
            if let Err(shutdown_err) = node.shutdown().await {
                log::error!("Failed to shut down node: {shutdown_err:?}");
            }
            return Err(err);
        }
    };
    let http_client = app_node.http_client.clone();
    *SLOT.lock().await = Some(app_node);
    bump_generation();

    Ok(AcquiredNode {
        node,
        http_client,
        is_new: true,
    })
}

/// Remove the cached node from the slot and tear it down, aborting app-specific
/// tasks and shutting the Node down exactly once. Holds [`LIFECYCLE_LOCK`] across
/// the teardown so it cannot interleave with an in-flight build. Returns whether
/// a node was actually torn down.
pub async fn clear() -> bool {
    let _lifecycle_guard = LIFECYCLE_LOCK.lock().await;
    let app_node = SLOT.lock().await.take();
    match app_node {
        Some(app_node) => {
            app_node.teardown().await;
            bump_generation();
            true
        }
        None => false,
    }
}
