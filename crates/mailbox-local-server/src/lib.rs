//! Spawn an in-process mailbox server that shares a node's iroh endpoint and
//! blob store, and announce it on the LAN via mDNS so peers can discover and
//! sync against it without any cloud service.

use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use std::sync::Arc;

use dashchat_utils::blob_sync::BlobDownloader;
use dashchat_utils::local_hub::LocalHubRegistry;
use iroh::EndpointId;
use iroh_blobs::BlobsProtocol;
use mailbox_server::{BlobSync, FetchConfig, ServerConfig, encode_mailbox_id};
use tokio::sync::mpsc::UnboundedSender;

pub use local_hub_discovery::LocalHubAnnouncementService;

/// A running in-process mailbox server. Call [`LocalMailboxServer::stop`] to
/// shut it down gracefully.
pub struct LocalMailboxServer {
    /// A loopback URL the server can be reached at locally (e.g. for health
    /// checks).
    pub url: String,
    pub port: u16,
    endpoint_id: EndpointId,
    local_hub_registry: LocalHubRegistry,
    stop_signal: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
    announcement: LocalHubAnnouncementService,
}

impl LocalMailboxServer {
    /// Retires the announcement, so peers hear this hub leave instead of
    /// waiting out its silence.
    pub async fn stop(self) {
        // Close the push port first: a push refused mid-shutdown falls back to
        // the HTTP upload, which the server still answers until it retires.
        self.local_hub_registry.deregister(self.endpoint_id);
        // Goodbye first, while the server is still serving: a browser that hears
        // it retires the hub at once, where a refused probe deliberately means
        // nothing.
        self.announcement.shutdown().await;
        let _ = self.stop_signal.send(());
        let served = self.task.await;
        if let Err(err) = served {
            log::error!("Local mailbox server task ended unexpectedly: {err}");
        }
    }
}

/// Parameters for the local mailbox server's blob synchronization layer.
#[derive(Debug, Clone)]
pub struct BlobSyncConfig {
    pub protocol: BlobsProtocol,
    pub downloader: Arc<dyn BlobDownloader>,
    pub fetch_config: Option<FetchConfig>,
    /// How long the mailbox defers dialing a blob's source after an announce that
    /// expects an inline upload; `None` uses the production default.
    pub upload_grace: Option<Duration>,
}

/// Spawn an in-process mailbox server sharing the given iroh endpoint and
/// blob store, so it serves blobs from the same store over the same endpoint. The
/// server is announced on the LAN via mDNS so peers can discover it and
/// sync against it without any cloud service. The returned server owns the
/// announcement; calling [`LocalMailboxServer::stop`] retires it.
///
/// The port is remembered beside `db_path` and reused across restarts, so
/// peers that discovered this hub keep reaching it.
///
/// `local_hub_registry` must be the handle the node's config holds: registering
/// here is what opens this endpoint's blob push port, which the node's
/// authorization loop guards.
pub async fn spawn_local_mailbox_server(
    db_path: PathBuf,
    blob_sync_config: BlobSyncConfig,
    endpoint: iroh::Endpoint,
    peer_addr_tx: UnboundedSender<iroh::EndpointAddr>,
    local_hub_registry: LocalHubRegistry,
) -> anyhow::Result<LocalMailboxServer> {
    let (listener, port) = {
        let db_path = db_path.clone();
        tokio::task::spawn_blocking(move || reserve_listener(&db_path)).await??
    };
    listener.set_nonblocking(true)?;
    let listener = tokio::net::TcpListener::from_std(listener)?;
    // Captured before `endpoint` is moved into the blob sync.
    let endpoint_id = endpoint.id();

    let mut blob_sync = BlobSync::shared(
        blob_sync_config.protocol,
        blob_sync_config.downloader,
        endpoint,
        peer_addr_tx,
    );
    if let Some(fetch_config) = blob_sync_config.fetch_config {
        blob_sync = blob_sync.with_fetch_config(fetch_config);
    }
    if let Some(upload_grace) = blob_sync_config.upload_grace {
        blob_sync = blob_sync.with_upload_grace(upload_grace);
    }

    let (stop_signal, stop_signal_rx) = tokio::sync::oneshot::channel::<()>();

    let task_registry = local_hub_registry.clone();
    let task = tokio::spawn(async move {
        let signal = async move {
            let _ = stop_signal_rx.await;
        };
        if let Err(e) = mailbox_server::spawn_server(
            db_path,
            listener,
            *dashchat_utils::NETWORK_ID,
            Some(ServerConfig {
                blob_sync: Some(blob_sync),
                ..ServerConfig::default()
            }),
            signal,
        )
        .await
        {
            log::error!("Local mailbox server failed: {e:?}");
        }
        // Backstop for a server that failed rather than being stopped: stop()
        // deregisters on the graceful path, and removal is idempotent.
        task_registry.deregister(endpoint_id);
    });

    let announcement = spawn_local_hub_announcement(endpoint_id, port)?;

    // Hosting a hub opens this endpoint's blob push port; stop() closes it.
    local_hub_registry.register(endpoint_id);

    Ok(LocalMailboxServer {
        url: format!("http://127.0.0.1:{port}"),
        port,
        endpoint_id,
        local_hub_registry,
        stop_signal,
        task,
        announcement,
    })
}

fn port_path(db_path: &Path) -> PathBuf {
    db_path.with_extension("port")
}

/// The socket to serve on, bound: on the port this hub served on last when it
/// is still free, so a restart does not strand every peer that discovered it at
/// the old one. Falls back to any free port, and remembers whichever it took.
///
/// Holding the socket is the reservation -- nothing can take the port between
/// here and the server taking it over.
pub fn reserve_listener(db_path: &Path) -> anyhow::Result<(std::net::TcpListener, u16)> {
    // A remembered port outlives its hub only as long as the store it belongs
    // to; next to a database that is gone it would pin an arbitrary port on a
    // fresh install.
    if !db_path.exists() {
        let _ = fs::remove_file(port_path(db_path));
    }
    let remembered = fs::read_to_string(port_path(db_path))
        .ok()
        .and_then(|port| port.trim().parse::<u16>().ok());
    let listener = match remembered {
        Some(port) => match std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)) {
            Ok(listener) => listener,
            Err(err) => {
                log::info!("Local mailbox port {port} is not free ({err}); taking another");
                any_free_listener()?
            }
        },
        None => any_free_listener()?,
    };
    let port = listener.local_addr()?.port();
    if remembered != Some(port) {
        if let Err(err) = fs::write(port_path(db_path), port.to_string()) {
            log::warn!("Failed to remember local mailbox port {port}: {err}");
        }
    }
    Ok((listener, port))
}

fn any_free_listener() -> anyhow::Result<std::net::TcpListener> {
    Ok(std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))?)
}

/// Announce a mailbox on the LAN so peers discover it. The instance id is the
/// hub's MailboxId (base64url-no-pad of the endpoint's public key). `port` is
/// where the server listens on every interface.
pub fn spawn_local_hub_announcement(
    endpoint_id: EndpointId,
    port: u16,
) -> anyhow::Result<LocalHubAnnouncementService> {
    LocalHubAnnouncementService::spawn(
        local_hub_discovery::service_name(),
        &encode_mailbox_id(endpoint_id),
        port,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The store a hub is restarting on: a remembered port only counts next to
    /// the database it was remembered for.
    fn db_path(dir: &tempfile::TempDir) -> PathBuf {
        let db_path = dir.path().join("mailbox.redb");
        if !db_path.exists() {
            fs::write(&db_path, b"").unwrap();
        }
        db_path
    }

    fn remembered_port(db_path: &Path) -> Option<u16> {
        fs::read_to_string(port_path(db_path))
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    #[test]
    fn a_hub_serves_on_the_port_it_served_on_last() {
        let dir = tempfile::tempdir().unwrap();
        let (listener, first) = reserve_listener(&db_path(&dir)).unwrap();
        drop(listener);
        let (_, again) = reserve_listener(&db_path(&dir)).unwrap();
        if again != first {
            // These run in parallel: another test can take the port in the
            // moment it is free between the two calls. The replacement is then
            // what is remembered, which is the case the next test covers.
            assert_eq!(remembered_port(&db_path(&dir)), Some(again));
            return;
        }
        assert_eq!(again, first);
    }

    #[test]
    fn a_remembered_port_that_is_no_longer_free_is_replaced_and_remembered() {
        let dir = tempfile::tempdir().unwrap();
        // Holding the first reservation is what makes its port unavailable.
        let (taken, first) = reserve_listener(&db_path(&dir)).unwrap();
        let (held, second) = reserve_listener(&db_path(&dir)).unwrap();
        assert_ne!(second, first);

        // The new port is the one remembered from here on, whether or not the
        // old one comes free again.
        drop(taken);
        drop(held);
        assert_eq!(reserve_listener(&db_path(&dir)).unwrap().1, second);
    }

    /// Discovery only announces IPv4 addresses, so that is what peers dial.
    #[test]
    fn a_hub_accepts_ipv4_connections() {
        let dir = tempfile::tempdir().unwrap();
        let (_listener, port) = reserve_listener(&db_path(&dir)).unwrap();
        std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    }

    #[test]
    fn a_hub_with_nothing_remembered_takes_any_free_port() {
        let dir = tempfile::tempdir().unwrap();
        assert!(reserve_listener(&db_path(&dir)).is_ok());
        assert!(port_path(&db_path(&dir)).exists());
    }
}
