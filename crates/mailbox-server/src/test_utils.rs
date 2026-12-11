use std::{sync::Arc, time::Duration};

use axum_test::{TestServer, TestServerConfig, Transport};
use redb::Database;
use tempfile::NamedTempFile;
use tokio::task::JoinSet;

use crate::{create_app, BlobSync, ServerConfig, BLIPS_TABLE, WATERMARKS_TABLE};

pub const LONG_AGO: Duration = Duration::from_hours(100 * 24); // 100 days

pub fn create_test_db() -> (Database, NamedTempFile) {
    let temp_file = NamedTempFile::new().unwrap();
    let db = Database::create(temp_file.path()).unwrap();

    let write_txn = db.begin_write().unwrap();
    {
        let _blips_table = write_txn.open_table(BLIPS_TABLE).unwrap();
        let _watermarks_table = write_txn.open_table(WATERMARKS_TABLE).unwrap();
    }
    write_txn.commit().unwrap();

    (db, temp_file)
}

pub async fn test_blob_sync() -> BlobSync {
    let dir = tempfile::tempdir().expect("tempdir");
    let key = iroh::SecretKey::generate();
    let bs = BlobSync::new(
        key,
        dir.path().to_path_buf(),
        None,
        *dashchat_utils::NETWORK_ID,
    )
    .await
    .expect("blob sync");
    std::mem::forget(dir);
    bs
}

/// Creates a test server with HTTP transport so server_address() works
pub async fn create_test_server() -> (TestServer, NamedTempFile) {
    let (db, temp_file) = create_test_db();
    let push_tasks = Arc::new(tokio::sync::Mutex::new(JoinSet::new()));
    let blob_sync = test_blob_sync().await;
    let app = create_app(
        Arc::new(db),
        None,
        push_tasks,
        blob_sync,
        ServerConfig::default(),
    );
    let config = TestServerConfig {
        transport: Some(Transport::HttpRandomPort),
        ..TestServerConfig::default()
    };
    let server = TestServer::new_with_config(app, config).unwrap();
    (server, temp_file)
}

/// A standalone mailbox server with its own iroh endpoint and blob store, as
/// the cloud mailbox runs. Stops when its last clone is dropped.
#[derive(Clone)]
pub struct StandaloneMailbox {
    pub url: String,
    pub id: String,
    pub endpoint_addr: iroh::EndpointAddr,
    _dir: Arc<tempfile::TempDir>,
    _stop: Arc<tokio::sync::oneshot::Sender<()>>,
}

pub async fn spawn_standalone_mailbox() -> StandaloneMailbox {
    spawn_standalone_mailbox_on(std::net::Ipv4Addr::LOCALHOST.into()).await
}

/// A standalone mailbox reachable at `ip`, for a mailbox other hosts dial.
pub async fn spawn_standalone_mailbox_on(ip: std::net::IpAddr) -> StandaloneMailbox {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("mailbox.redb");
    let listener = tokio::net::TcpListener::bind((ip, 0)).await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let signal = async move {
            let _ = stopped.await;
        };
        if let Err(err) =
            crate::spawn_server(db_path, listener, *dashchat_utils::NETWORK_ID, None, signal).await
        {
            tracing::error!("standalone test mailbox failed: {err:?}");
        }
    });
    let health = health_once_ready(&url).await;
    StandaloneMailbox {
        url,
        id: health.endpoint_id,
        endpoint_addr: health.endpoint_addr,
        _dir: Arc::new(dir),
        _stop: Arc::new(stop),
    }
}

async fn health_once_ready(url: &str) -> crate::HealthResponse {
    let health = format!("{url}/health");
    for _ in 0..100 {
        if let Ok(response) = reqwest::get(&health).await {
            if let Ok(health) = response.json().await {
                return health;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("mailbox /health never became ready at {health}");
}

impl StandaloneMailbox {
    /// Resolves to the moment the mailbox first holds `hash`.
    pub async fn when_it_holds(&self, hash: iroh_blobs::Hash) -> std::time::Instant {
        let stored = format!("{}/blobs/{hash}/stored", self.url);
        loop {
            if let Ok(response) = reqwest::get(&stored).await {
                let held = response.json::<crate::BlobStoredResponse>().await;
                if held.is_ok_and(|held| held.stored) {
                    return std::time::Instant::now();
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}
