use axum::{
    body::Body,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use p2panda_net::NetworkId;
use push_notifications_client::client::PushNotificationsClient;
use redb::{Database, TableHandle};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::{future::Future, path::PathBuf, time::Duration};
use tokio::task::JoinSet;
use tower::ServiceExt as _;
use tower_http::{cors::CorsLayer, timeout::RequestBodyTimeoutLayer, trace::TraceLayer};

mod blip;
mod blips_table;
mod blob_sync;
mod cleanup;
mod get_blips;
mod notify_topics_subscribers;
mod register_hashes;
mod register_peer;
mod report;
mod reports_table;
mod server_key;
mod store_blips;
mod watermark;
mod watermarks_table;

#[cfg(feature = "test_utils")]
pub mod test_utils;

// Must comfortably exceed the UI's 16 MiB per-message attachment cap: blips
// arrive base64-encoded in a JSON body (~1.33x the raw bytes, plus operation
// envelope overhead), and one store request can batch several operations.
const MAX_PAYLOAD_SIZE: usize = 64 * 1024 * 1024; // 64 MB

/// How long a request body may go without a single byte arriving before the
/// connection is failed. Per-read inactivity, so slow uploads on bad links
/// still complete; without it a client vanishing mid-request on a dead link
/// (no FIN/RST) pins the connection — and with it the graceful shutdown —
/// forever (<https://github.com/dash-chat/dash-chat/issues/830>).
pub const DEFAULT_REQUEST_BODY_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a connection may take to deliver a complete request head before
/// the server closes it. Also bounds how long an idle keep-alive connection
/// stays open: the clock arms on every head read, including the one waiting
/// for the next request. Matches hyper's own default, which is inert until a
/// timer is installed.
pub const DEFAULT_HEADER_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a stop signal lets in-flight connections finish their current
/// request before their tasks are aborted. A courtesy for quick requests:
/// anything slow (a big upload on a bad link) is cut and retried by the
/// client, because a stop should feel instant.
pub const DEFAULT_SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

pub use blip::Blip;
pub use blips_table::{BlipsKey, BlipsKeyError, BlipsKeyPrefix, BLIPS_TABLE};
pub use blob_sync::{BlobFetchPool, BlobSync};
pub use cleanup::{cleanup_old_messages, spawn_cleanup_task};
pub use dashchat_utils::FetchConfig;
pub use get_blips::{
    get_blips_for_topics, GetBlipsForTopicResponse, GetBlipsRequest, GetBlipsResponse,
};
pub use register_hashes::{
    record_blob_sources, register_hashes, upload_blob, BlobStoredResponse, RegisterHashesRequest,
    RegisterHashesResponse, UploadBlobResponse,
};
pub use register_peer::RegisterPeerRequest;
pub use reports_table::REPORTS_TABLE;
pub use server_key::{load_or_create_secret_key, SERVER_KEY_TABLE};
pub use store_blips::{store_blips, StoreBlipsRequest, StoreBlipsResponse};
pub use watermark::compute_initial_watermarks;
pub use watermarks_table::{WatermarksKey, WatermarksKeyError, WATERMARKS_TABLE};

pub type TopicId = String;
pub type Author = String;

pub use dashchat_utils::SeqNum;

/// Encode an iroh EndpointId as the canonical MailboxId string (base64url, no pad).
pub fn encode_mailbox_id(id: iroh::EndpointId) -> String {
    URL_SAFE_NO_PAD.encode(id.as_bytes())
}

/// Parse a MailboxId string back into an iroh EndpointId.
pub fn decode_mailbox_id(s: &str) -> anyhow::Result<iroh::EndpointId> {
    let bytes = URL_SAFE_NO_PAD.decode(s)?;
    let arr: [u8; 32] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| anyhow::anyhow!("MailboxId is not 32 bytes"))?;
    Ok(iroh::EndpointId::from_bytes(&arr)?)
}

#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Database>,
    pub push_client: Option<Arc<PushNotificationsClient>>,
    pub push_tasks: Arc<tokio::sync::Mutex<JoinSet<()>>>,
    pub blob_sync: BlobSync,
}

#[derive(Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub endpoint_id: String,
    /// The mailbox endpoint's dialing address (relay + direct addresses), so
    /// clients can add it to their p2panda address book and dial this mailbox
    /// by its EndpointId rather than only knowing the bare id.
    pub endpoint_addr: iroh::EndpointAddr,
}

fn db_path_blobs_dir(db_path: &std::path::Path) -> std::path::PathBuf {
    db_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("mailbox_blobs")
}

/// Parse a p2p network id given as 64 hex characters.
pub fn parse_network_id(hex: &str) -> Result<NetworkId, hex::FromHexError> {
    hex::FromHex::from_hex(hex)
}

/// Config options for the mailbox server. `None` passed to [`spawn_server`]
/// means `ServerConfig::default()`.
#[derive(Clone)]
pub struct ServerConfig {
    /// Reject HTTP blob uploads with 410 Gone (e2e knob for proving blob
    /// delivery goes over iroh push).
    pub disable_blob_http_upload: bool,
    /// Never run the blob fetch loop, so announced blobs are never pulled
    /// from their sources (e2e knob for proving blob delivery goes over
    /// client push, not mailbox pull).
    pub disable_blob_fetch: bool,
    /// How long a request body may stall mid-read before the connection is
    /// failed; see [`DEFAULT_REQUEST_BODY_TIMEOUT`].
    pub request_body_timeout: Duration,
    /// How long a connection may take to deliver a complete request head
    /// before the server closes it; see [`DEFAULT_HEADER_READ_TIMEOUT`].
    pub header_read_timeout: Duration,
    /// Grace period for in-flight requests to finish once a stop signal
    /// arrives; anything still running when it expires is aborted, so a
    /// hanged connection can't hold the shutdown hostage.
    pub shutdown_drain_timeout: Duration,
    pub push_notifications_url: Option<String>,
    pub relay_url: Option<iroh::RelayUrl>,
    pub blob_sync: Option<BlobSync>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            disable_blob_http_upload: false,
            disable_blob_fetch: false,
            request_body_timeout: DEFAULT_REQUEST_BODY_TIMEOUT,
            header_read_timeout: DEFAULT_HEADER_READ_TIMEOUT,
            shutdown_drain_timeout: DEFAULT_SHUTDOWN_DRAIN_TIMEOUT,
            push_notifications_url: None,
            relay_url: None,
            blob_sync: None,
        }
    }
}

/// Run the mailbox server on `listener` until `signal` resolves. `relay_url`
/// and `network_id` configure the standalone [`BlobSync`] built when
/// `blob_sync` is `None`.
///
/// Takes the socket already bound, so whoever reserved the port holds it until
/// this takes over and a failure to bind is theirs to report.
pub async fn spawn_server(
    db_path: PathBuf,
    listener: tokio::net::TcpListener,
    network_id: NetworkId,
    config: Option<ServerConfig>,
    signal: impl Future<Output = ()> + Send + 'static,
) -> Result<(), Box<dyn std::error::Error>> {
    let config = config.unwrap_or_default();
    let db = init_db(db_path.clone())?;
    let db_arc = Arc::new(db);

    // Spawn background cleanup task
    let cleanup_task = spawn_cleanup_task(Arc::clone(&db_arc));
    tracing::info!("Started background cleanup task (runs every 5 minutes)");

    let blob_sync = match config.blob_sync.clone() {
        Some(blob_sync) => blob_sync,
        None => {
            let secret_key = load_or_create_secret_key(&db_arc)
                .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
            let blobs_root = db_path_blobs_dir(&db_path);
            BlobSync::new(secret_key, blobs_root, config.relay_url.clone(), network_id).await?
        }
    };
    tracing::info!("Mailbox iroh endpoint id: {}", blob_sync.endpoint_id());
    let blob_fetch_handle = if config.disable_blob_fetch {
        None
    } else {
        Some(blob_sync.spawn_fetch_loop(blob_sync.fetch_config()))
    };
    let blob_gc_handle = blob_sync.spawn_blob_gc_task();

    let push_client = match config.push_notifications_url.as_ref() {
        Some(url) => {
            tracing::info!("Push notifications integration enabled: {url}");
            Some(Arc::new(PushNotificationsClient::new(url.clone())?))
        }
        None => None,
    };

    let push_tasks = Arc::new(tokio::sync::Mutex::new(JoinSet::new()));
    let app = create_app(
        db_arc,
        push_client,
        Arc::clone(&push_tasks),
        blob_sync,
        config.clone(),
    );

    let addr = listener.local_addr()?;

    tracing::info!("Mailbox server listening on {}", addr);

    serve(listener, app, signal, config).await;

    // TODO: cleanup task needs to be cleaned up even if the server is aborted.
    //      the database stays open as long as this task holds a reference to the db arc.

    // Drain pending push notification tasks before shutting down
    let mut tasks = push_tasks.lock().await;
    while tasks.join_next().await.is_some() {}

    cleanup_task.abort();
    if let Some(handle) = blob_fetch_handle {
        handle.abort();
    }
    if let Some(handle) = blob_gc_handle {
        handle.abort();
    }
    tracing::info!("Mailbox server gracefully shut down");

    Ok(())
}

/// Serve `app` on `listener` until `signal` resolves, then shut down:
/// in-flight connections get `shutdown_drain_timeout` to finish their current
/// request gracefully, after which their tasks are aborted — dropping the
/// in-flight handler and its store and db handles, so a hub restart can
/// reopen the db at once. Connection tasks are owned in a [`JoinSet`] because
/// `axum::serve` spawns them detached, where a connection stuck outside any
/// handler (a stalled request body, a response write to a dead peer, a client
/// that stopped mid-headers) outlives the shutdown and pins the db.
async fn serve(
    listener: tokio::net::TcpListener,
    app: Router,
    signal: impl Future<Output = ()>,
    config: ServerConfig,
) {
    tokio::pin!(signal);

    let graceful = GracefulShutdown::new();
    let mut connections = JoinSet::new();

    loop {
        tokio::select! {
            biased;
            // Stop first: a busy accept loop must not delay the shutdown.
            _ = signal.as_mut() => break,
            // Reap finished connections so the set cannot grow unbounded;
            // guarded because join_next on an empty set resolves at once.
            Some(finished) = connections.join_next(), if !connections.is_empty() => {
                if let Ok(Err(err)) = finished {
                    tracing::debug!("Connection ended with error: {err}");
                }
            }
            accepted = listener.accept() => {
                // Same policy as axum::serve: an accept error must not take
                // the server down (and must not skip spawn_server's teardown).
                let (stream, _) = match accepted {
                    Ok(conn) => conn,
                    Err(err) => {
                        handle_accept_error(&err).await;
                        continue;
                    }
                };
                let io = TokioIo::new(stream);
                let tower_service = app
                    .clone()
                    .map_request(|req: hyper::Request<hyper::body::Incoming>| req.map(Body::new));
                let hyper_service = TowerToHyperService::new(tower_service);
                let watcher = graceful.watcher();
                connections.spawn(async move {
                    let mut builder = hyper::server::conn::http1::Builder::new();
                    // The timer must come with the timeout: hyper panics on a
                    // configured timeout with no timer.
                    builder
                        .timer(TokioTimer::new())
                        .header_read_timeout(config.header_read_timeout);
                    let conn = builder.serve_connection(io, hyper_service);
                    watcher.watch(conn).await
                });
            }
        }
    }

    // Free the port before the drain so an immediate restart can rebind it.
    drop(listener);

    let drained = graceful.shutdown();
    tokio::pin!(drained);
    if tokio::time::timeout(config.shutdown_drain_timeout, drained.as_mut())
        .await
        .is_err()
    {
        tracing::warn!(
            "Graceful shutdown did not drain in {:?}; aborting stuck connections",
            config.shutdown_drain_timeout
        );
        connections.abort_all();
        while connections.join_next().await.is_some() {}
    }
}

/// Accept errors must not take the server down: connection-level errors (a
/// client that reset mid-handshake) are skipped silently; anything else (e.g.
/// fd exhaustion) is logged and retried after a backoff. Same policy as
/// axum::serve, itself inherited from hyper 0.14.
async fn handle_accept_error(err: &std::io::Error) {
    if matches!(
        err.kind(),
        std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::ConnectionReset
    ) {
        return;
    }
    tracing::error!("accept error: {err}");
    tokio::time::sleep(Duration::from_secs(1)).await;
}

async fn health_check(State(state): State<AppState>) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
        endpoint_id: encode_mailbox_id(state.blob_sync.endpoint_id()),
        endpoint_addr: state.blob_sync.endpoint_addr(),
    })
}

pub fn init_db(db_path: PathBuf) -> Result<Database, Box<dyn std::error::Error>> {
    tracing::info!("Opening redb database at {:?}", db_path);

    if let Some(parent) = db_path.parent().filter(|p| !p.exists()) {
        std::fs::create_dir_all(parent)?;
    }

    let db = Database::create(&db_path)?;

    let write_txn = db.begin_write()?;
    drop_legacy_tables(&write_txn)?;
    {
        let _blips_table = write_txn.open_table(BLIPS_TABLE)?;
        let _watermarks_table = write_txn.open_table(WATERMARKS_TABLE)?;
        let _server_key_table = write_txn.open_table(SERVER_KEY_TABLE)?;
        let _reports_table = write_txn.open_table(REPORTS_TABLE)?;
    }
    write_txn.commit()?;

    // Compute initial watermarks from existing blips
    compute_initial_watermarks(&db)?;

    tracing::info!("Database initialized successfully");

    Ok(db)
}

/// Drop tables superseded by a versioned rename. Their key layout no longer
/// matches, so their rows can never be read, served or pruned.
fn drop_legacy_tables(write_txn: &redb::WriteTransaction) -> Result<(), redb::Error> {
    const LEGACY_TABLES: [&str; 2] = ["blips", "watermarks"];
    let legacy: Vec<_> = write_txn
        .list_tables()?
        .filter(|table| LEGACY_TABLES.contains(&table.name()))
        .collect();
    for table in legacy {
        tracing::info!("Dropping legacy table {}", table.name());
        write_txn.delete_table(table)?;
    }
    Ok(())
}

pub fn create_app(
    db: Arc<Database>,
    push_client: Option<Arc<PushNotificationsClient>>,
    push_tasks: Arc<tokio::sync::Mutex<JoinSet<()>>>,
    blob_sync: BlobSync,
    config: ServerConfig,
) -> Router {
    let state = AppState {
        db,
        push_client,
        push_tasks,
        blob_sync,
    };

    let router = Router::new()
        .route("/health", get(health_check))
        .route("/blips/store", post(store_blips))
        .route(
            "/blobs/register-hashes",
            post(register_hashes::register_hashes),
        )
        .route("/blips/get", post(get_blips_for_topics))
        .route("/peers/register", post(register_peer::register_peer))
        .route("/report", post(report::report))
        .route(
            "/blobs/{hash}/stored",
            get(register_hashes::query_blob_stored),
        );

    // The disabled knob rejects explicitly: a bare 404 would read as a routing
    // bug in client logs, where 410 says the server refuses on purpose.
    let router = if config.disable_blob_http_upload {
        router.route("/blobs/upload", post(blob_upload_disabled))
    } else {
        router.route("/blobs/upload", post(register_hashes::upload_blob))
    };

    router
        .layer(CorsLayer::permissive())
        .layer(DefaultBodyLimit::max(MAX_PAYLOAD_SIZE))
        .layer(RequestBodyTimeoutLayer::new(config.request_body_timeout))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn blob_upload_disabled() -> (StatusCode, &'static str) {
    (
        StatusCode::GONE,
        "blob HTTP upload is disabled on this mailbox",
    )
}

#[cfg(test)]
mod tests {
    use redb::{ReadableDatabase, TableDefinition};

    use super::*;

    /// Connection-level accept errors are skipped without delay; anything else
    /// gets the 1s backoff, and neither returns early.
    #[tokio::test(start_paused = true)]
    async fn accept_errors_are_skipped_or_backed_off() {
        use std::io::ErrorKind::*;
        for kind in [ConnectionRefused, ConnectionAborted, ConnectionReset] {
            let before = tokio::time::Instant::now();
            handle_accept_error(&std::io::Error::new(kind, "test")).await;
            assert_eq!(before.elapsed(), Duration::ZERO);
        }

        let before = tokio::time::Instant::now();
        handle_accept_error(&std::io::Error::new(AddrInUse, "test")).await;
        assert_eq!(before.elapsed(), Duration::from_secs(1));
    }

    #[test]
    fn init_db_drops_legacy_tables() {
        const LEGACY_BLIPS: TableDefinition<u64, &[u8]> = TableDefinition::new("blips");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.redb");
        {
            let db = Database::create(&path).unwrap();
            let txn = db.begin_write().unwrap();
            txn.open_table(LEGACY_BLIPS)
                .unwrap()
                .insert(1, b"old".as_slice())
                .unwrap();
            txn.commit().unwrap();
        }

        let db = init_db(path).unwrap();
        let names: Vec<String> = db
            .begin_read()
            .unwrap()
            .list_tables()
            .unwrap()
            .map(|table| table.name().to_string())
            .collect();
        assert!(!names.contains(&"blips".to_string()), "{names:?}");
        assert!(names.contains(&"blips_v2".to_string()), "{names:?}");
    }
}
