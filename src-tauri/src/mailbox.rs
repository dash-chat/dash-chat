use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::Arc;

use dashchat_node::mailbox::MailboxOperation;
use local_hub_discovery::{DiscoveredHub, LocalHubDiscoveryService};
use mailbox_client::backends::toy::ToyMailboxClient;
use mailbox_client::HttpClient;
use tokio::sync::{broadcast, watch};
use tokio_util::task::AbortOnDropHandle;

/// How long a hub that did not take our address waits before we try again.
const HAND_OVER_RETRY: std::time::Duration = std::time::Duration::from_secs(5);

pub(crate) const PRODUCTION_MAILBOX_URL: &str = "https://mailbox.production.darksoil.studio";

#[cfg(not(mobile))]
pub mod server;

/// Returns the mailbox URL to use.
///
/// Resolution order:
/// 1. `MAILBOX_URL` runtime env var (E2E tests)
/// 2. `MAILBOX_URL` compile-time env var (set by build.rs in debug builds)
/// 3. Production URL
pub fn default_mailbox_url() -> String {
    if let Ok(url) = std::env::var("MAILBOX_URL") {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            log::error!(
                "MAILBOX_URL env var is not a valid URL: {url}, falling back to next option"
            );
        } else {
            return url;
        }
    }
    if let Some(url) = option_env!("MAILBOX_URL") {
        log::info!("Using compile-time MAILBOX_URL: {url}");
        return url.to_string();
    }
    PRODUCTION_MAILBOX_URL.to_string()
}

/// The id of the mailbox whose URL is the cloud URL, if any.
///
/// "Cloud" is an app-level concept — the generic `Mailboxes` manager has no
/// notion of it — so we identify it by matching `default_mailbox_url()` against
/// each registered mailbox's client URL. When no registered mailbox matches
/// (e.g. after a cold start while the cloud server is unreachable, so it can't
/// be re-registered), we fall back to the URL persisted in the sync tracker so
/// a previously-delivered message still resolves to the cloud mailbox. Returns
/// `None` only when the cloud mailbox has never been reached on this device.
pub(crate) async fn cloud_mailbox_id(
    node: &dashchat_node::Node,
) -> Option<mailbox_client::MailboxId> {
    let cloud_url = default_mailbox_url();
    let ids = node.mailboxes.active_mailbox_ids().borrow().clone();
    for id in ids {
        if let Some(tm) = node.mailboxes.tracked_mailbox(&id).await {
            if tm.client().await.url().as_deref() == Some(&cloud_url) {
                return Some(id);
            }
        }
    }
    node.mailboxes
        .operation_tracker()
        .mailbox_id_for_url(&cloud_url)
        .await
        .unwrap_or(None)
}

/// Poll the cloud mailbox now without presuming the result: one success
/// restores Active, one failure only confirms an existing backoff. Falls back
/// to nudging the poll loop when the cloud mailbox has never been reached.
#[cfg(mobile)]
pub(crate) async fn probe_cloud_mailbox(node: &dashchat_node::Node) {
    match cloud_mailbox_id(node).await {
        Some(cloud_id) => node.mailboxes.probe(cloud_id).await,
        None => node.mailboxes.nudge_poll_loop(),
    }
}

/// Keep the node's mailbox manager in step with the local hubs on the LAN, and
/// keep those hubs holding our dialing address.
pub fn spawn_local_mailbox_mdns_discovery(
    node: dashchat_node::Node,
    http: Arc<HttpClient>,
) -> anyhow::Result<AbortOnDropHandle<()>> {
    let discovery = LocalHubDiscoveryService::spawn(local_hub_discovery::service_name());
    let hubs = discovery.hubs();

    let handler_task = tokio::spawn(async move {
        let _discovery = discovery;
        let _handing_over = AbortOnDropHandle::new(tokio::spawn(hand_over_our_addr(
            node.clone(),
            http.clone(),
            hubs.clone(),
        )));
        register_local_hubs(node, http, hubs).await;
    });

    Ok(AbortOnDropHandle::new(handler_task))
}

/// Register the hubs discovery publishes and drop the ones it stops publishing.
///
/// Discovery is the only authority on which hubs are there: letting how a
/// mailbox is faring decide what stays registered made a hub that answers TCP
/// while failing HTTP churn through register and unregister.
async fn register_local_hubs(
    node: dashchat_node::Node,
    http: Arc<HttpClient>,
    mut hubs: watch::Receiver<BTreeMap<String, DiscoveredHub>>,
) {
    let mut ours: BTreeSet<String> = BTreeSet::new();
    loop {
        let mut current = hubs.borrow_and_update().clone();
        current.retain(|id, _| valid_mailbox_id(id));
        reconcile(&node, &http, &mut ours, &current).await;
        if hubs.changed().await.is_err() {
            return;
        }
    }
}

/// No client can be built for a hub whose announced id is not a mailbox id, now
/// or on a retry.
fn valid_mailbox_id(id: &mailbox_client::MailboxId) -> bool {
    let valid = mailbox_client::addr_from_id(id).is_ok();
    if !valid {
        log::warn!("Ignoring a local hub whose id names no mailbox: {id}");
    }
    valid
}

/// A hub the node already holds at the nearest address it answers on is left
/// alone; anywhere else it is registered again, so the sort decides where a hub
/// is polled rather than whichever address won the probe race.
async fn reconcile(
    node: &dashchat_node::Node,
    http: &Arc<HttpClient>,
    ours: &mut BTreeSet<String>,
    current: &BTreeMap<String, DiscoveredHub>,
) {
    for hub in current.values() {
        let Some(&addr) = hub.answered_at.first() else {
            continue;
        };
        ours.insert(hub.mailbox_id.clone());
        if registered_url(node, hub).await.as_deref() != Some(hub_url(addr).as_str()) {
            register_local_hub(node, http, hub, addr).await;
        }
    }
    // Only what this loop put there: inferring it from the node's mailboxes
    // would tear down anything else that ever registers one.
    let gone: Vec<String> = ours
        .iter()
        .filter(|id| !current.contains_key(*id))
        .cloned()
        .collect();
    for id in gone {
        if node.mailboxes.unregister(&id).await {
            log::info!("*** Removed local mailbox client via mdns: {id} ***");
        }
        ours.remove(&id);
    }
}

/// Where the node holds this hub's mailbox, if it holds one at all. A url, not
/// an address, so this and [`hub_url`] cannot drift apart silently.
async fn registered_url(node: &dashchat_node::Node, hub: &DiscoveredHub) -> Option<String> {
    let tracked = node.mailboxes.tracked_mailbox(&hub.mailbox_id).await?;
    tracked.client().await.url()
}

fn hub_url(addr: SocketAddr) -> String {
    format!("http://{addr}")
}

/// Safe to re-run — `MailboxManager::register` swaps the client in place —
/// which matters because [`reconcile`] runs this again whenever the address the
/// node holds is no longer the nearest one the hub answers on.
async fn register_local_hub(
    node: &dashchat_node::Node,
    http: &Arc<HttpClient>,
    hub: &DiscoveredHub,
    addr: SocketAddr,
) {
    let id = &hub.mailbox_id;
    let url = hub_url(addr);
    let client = match hub_client(node, http, id, addr) {
        Ok(client) => client,
        Err(err) => {
            log::warn!("Local hub announced an id that names no mailbox ({id}): {err}");
            return;
        }
    };
    node.mailboxes
        .register(
            client
                .with_blob_reader(node.blob_reader())
                .with_blob_pusher(node.blob_pusher().await),
        )
        .await;
    log::info!("*** Registered local mailbox client via mdns: {id} ({url}) ***");
}

fn hub_client(
    node: &dashchat_node::Node,
    http: &Arc<HttpClient>,
    id: &str,
    addr: SocketAddr,
) -> anyhow::Result<ToyMailboxClient<MailboxOperation>> {
    Ok(ToyMailboxClient::new(
        mailbox_client::addr_from_id(&id.to_string())?,
        hub_url(addr),
        node.endpoint_id(),
        node.unfetched_blob_tracker(),
        node.mailboxes.upload_tracker(),
        http.clone(),
    ))
}

/// Hand each hub our dialing address, and hand it over again whenever ours
/// changes: a hub cannot tell us that it moved, and it needs the new one to
/// reach us as a blob source.
///
/// Off the registering loop, which must not wait on a hub that has just left
/// the LAN and takes seconds to fail.
async fn hand_over_our_addr(
    node: dashchat_node::Node,
    http: Arc<HttpClient>,
    mut hubs: watch::Receiver<BTreeMap<String, DiscoveredHub>>,
) {
    let mut network = network_watch::network_change();
    let mut handed_over: BTreeMap<String, SocketAddr> = BTreeMap::new();
    loop {
        let mut current = hubs.borrow_and_update().clone();
        current.retain(|id, _| valid_mailbox_id(id));
        // A hub that left forgot our address, so it has to be told again if it
        // comes back at the address it left from.
        handed_over.retain(|id, _| current.contains_key(id));
        // Together, not in turn: a hub that answers a probe but stalls on HTTP
        // would otherwise hold up every hub behind it for two request timeouts.
        let done = futures::future::join_all(
            hubs_missing_our_addr(&current, &handed_over)
                .into_iter()
                .map(|(id, addr)| {
                    let node = &node;
                    let http = &http;
                    async move {
                        exchange_addrs(node, http, &id, addr)
                            .await
                            .then_some((id, addr))
                    }
                }),
        )
        .await;
        // Only what succeeded: a hub wrongly recorded as told would never be
        // told again.
        handed_over.extend(done.into_iter().flatten());
        let outstanding = !hubs_missing_our_addr(&current, &handed_over).is_empty();
        tokio::select! {
            stopped = hubs.changed() => {
                if stopped.is_err() {
                    return;
                }
            }
            changed = network.recv() => {
                if matches!(changed, Err(broadcast::error::RecvError::Closed)) {
                    return;
                }
                handed_over.clear();
            }
            // A hub that keeps answering where it always did publishes no
            // change, so without this the loop would never wake to try a
            // failed one again.
            _ = tokio::time::sleep(HAND_OVER_RETRY), if outstanding => {}
        }
    }
}

/// The hubs that do not hold our address at the place they now answer.
fn hubs_missing_our_addr(
    current: &BTreeMap<String, DiscoveredHub>,
    handed_over: &BTreeMap<String, SocketAddr>,
) -> Vec<(String, SocketAddr)> {
    current
        .values()
        .filter_map(|hub| {
            let &addr = hub.answered_at.first()?;
            (handed_over.get(&hub.mailbox_id) != Some(&addr))
                .then(|| (hub.mailbox_id.clone(), addr))
        })
        .collect()
}

/// Learn the hub's dialing address for the address book and hand it ours, so
/// blobs can move either way without waiting on p2panda mDNS resolution.
///
/// Reports whether the hub now holds our address, so a failed exchange is tried
/// again rather than recorded as done.
async fn exchange_addrs(
    node: &dashchat_node::Node,
    http: &Arc<HttpClient>,
    id: &str,
    addr: SocketAddr,
) -> bool {
    let hub = match hub_client(node, http, id, addr) {
        Ok(hub) => hub,
        Err(err) => {
            log::warn!("Local hub announced an id that names no mailbox ({id}): {err}");
            return false;
        }
    };
    let learnt = match hub.health().await {
        Ok(health) => match node.insert_peer_addr(health.endpoint_addr).await {
            Ok(()) => true,
            Err(err) => {
                log::warn!("Failed to add local mailbox {id} addr to address book: {err}");
                false
            }
        },
        Err(err) => {
            log::warn!("Failed to fetch local mailbox {id} health for address book: {err}");
            false
        }
    };
    let handed_over = match node.register_with_mailbox(&hub).await {
        Ok(()) => true,
        Err(err) => {
            log::warn!("Failed to register our addr with local mailbox {id}: {err}");
            false
        }
    };
    learnt && handed_over
}
