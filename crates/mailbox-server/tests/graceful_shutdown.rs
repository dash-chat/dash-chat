use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use mailbox_server::{init_db, spawn_server, BlobSync, ServerConfig};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

struct TestServer {
    addr: SocketAddr,
    db_path: PathBuf,
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

async fn spawn_test_server(
    blob_sync: Option<BlobSync>,
    config: Option<mailbox_server::ServerConfig>,
) -> TestServer {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("mailbox.redb");
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();

    let config = ServerConfig {
        blob_sync,
        ..config.unwrap_or_default()
    };
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let task_db_path = db_path.clone();
    let task = tokio::spawn(async move {
        if let Err(err) = spawn_server(
            task_db_path,
            listener,
            *dashchat_utils::NETWORK_ID,
            Some(config),
            async move {
                let _ = stop_rx.await;
            },
        )
        .await
        {
            panic!("mailbox server failed: {err:?}");
        }
    });

    wait_until_serving(addr).await;

    TestServer {
        addr,
        db_path,
        stop: stop_tx,
        task,
        _dir: dir,
    }
}

/// Poll /health until the server answers, i.e. axum is serving.
async fn wait_until_serving(addr: SocketAddr) {
    let client = reqwest::Client::new();
    let url = format!("http://{addr}/health");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(response) = client.get(&url).send().await {
            if response.status().is_success() {
                return;
            }
        }
        assert!(Instant::now() < deadline, "server never started serving");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Open a connection that starts a chunked POST to `path` and then goes
/// silent mid-body without closing the socket — a client vanishing on dead
/// Wi-Fi. Chunked encoding, so no content-length limit can reject the request
/// upfront: one full chunk goes out, the next chunk header never arrives.
fn hanged_post(addr: SocketAddr, path: &str, content_type: &str) -> TcpStream {
    let mut hanged = TcpStream::connect(addr).unwrap();
    hanged
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\n\
                 Host: localhost\r\n\
                 Content-Type: {content_type}\r\n\
                 Transfer-Encoding: chunked\r\n\
                 \r\n\
                 8000\r\n"
            )
            .as_bytes(),
        )
        .unwrap();
    hanged.write_all(&[7u8; 0x8000]).unwrap();
    hanged
}

/// Trigger the shutdown and assert it completes: the hanged request must not
/// hold it hostage. Bounded past the production grace + confirm worst case.
async fn assert_shutdown_completes(server: TestServer, failure_message: &str) {
    server.stop.send(()).unwrap();

    tokio::time::timeout(Duration::from_secs(15), server.task)
        .await
        .expect(failure_message)
        .expect("server task panicked");
}

#[tokio::test]
async fn graceful_shutdown_completes_when_an_upload_hangs() {
    let server = spawn_test_server(None, None).await;
    let hanged = hanged_post(server.addr, "/blobs/upload", "application/octet-stream");

    // The connection must be mid-request when the shutdown starts: hyper
    // treats a connection whose bytes it hasn't read yet as idle and closes
    // it instantly, which is not the hang being reproduced.
    tokio::time::sleep(Duration::from_millis(500)).await;

    assert_shutdown_completes(
        server,
        "graceful shutdown never completed: a hanged upload connection blocks it (#830)",
    )
    .await;
    drop(hanged);
}

#[tokio::test]
async fn graceful_shutdown_completes_when_a_blip_store_hangs() {
    let server = spawn_test_server(None, None).await;
    let hanged = hanged_post(server.addr, "/blips/store", "application/json");

    // See graceful_shutdown_completes_when_an_upload_hangs for why the sleep.
    tokio::time::sleep(Duration::from_millis(500)).await;

    assert_shutdown_completes(
        server,
        "graceful shutdown never completed: a hanged blip store connection blocks it (#830)",
    )
    .await;
    drop(hanged);
}

/// Blob pushes arrive over the mailbox's iroh endpoint (QUIC) — a different
/// socket, protocol and task tree from the axum listener, which shutdown
/// never waits on. A push stream stalled mid-request must not affect it.
#[tokio::test]
async fn graceful_shutdown_completes_when_an_iroh_push_hangs() {
    let blobs_dir = tempfile::tempdir().unwrap();
    let blob_sync = BlobSync::new(
        iroh::SecretKey::generate(),
        blobs_dir.path().to_path_buf(),
        None,
        *dashchat_utils::NETWORK_ID,
    )
    .await
    .unwrap();
    let push_addr = blob_sync.endpoint().addr();
    let server = spawn_test_server(Some(blob_sync), None).await;

    // A client that opens a stream to the mailbox's blob push port and stalls
    // mid-request: two bytes of what the handler reads as a length-prefixed
    // request, then nothing, the connection held open.
    let client = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
        .bind()
        .await
        .unwrap();
    let alpn = p2panda_net::hash_protocol_id_with_network_id(
        iroh_blobs::ALPN,
        *dashchat_utils::NETWORK_ID,
    );
    let conn = client.connect(push_addr, &alpn).await.unwrap();
    let (mut send, _recv) = conn.open_bi().await.unwrap();
    send.write_all(&[7u8; 2]).await.unwrap();

    // Let the accept reach the blobs handler before the shutdown starts.
    tokio::time::sleep(Duration::from_millis(500)).await;

    assert_shutdown_completes(
        server,
        "graceful shutdown blocked on a hanged iroh push stream",
    )
    .await;
    drop((send, conn, client, blobs_dir));
}

/// Stop the server and assert the bounded shutdown completes. Returns the
/// tempdir so the db path outlives the stopped server.
async fn stop_server(server: TestServer, failure_message: &str) -> tempfile::TempDir {
    server.stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(15), server.task)
        .await
        .expect(failure_message)
        .expect("server task panicked");
    server._dir
}

/// A client that stops reading a large response
/// leaves hyper blocked mid-write — past the abort middleware, which only
/// reaches in-flight handlers. The shutdown completes, but the connection task
/// keeps the db open, so a hub restart cannot reopen it.
#[tokio::test]
async fn restart_reopens_db_when_a_response_write_is_stuck() {
    let server = spawn_test_server(None, None).await;
    let addr = server.addr;
    let db_path = server.db_path.clone();

    // A response far bigger than the kernel's socket buffers, so a client
    // that stops reading leaves hyper blocked mid-write.
    let blob = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        vec![7u8; 16 * 1024 * 1024],
    );
    reqwest::Client::new()
        .post(format!("http://{addr}/blips/store"))
        .json(&serde_json::json!({ "blips": { "topic": { "author": { "0": blob } } } }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    // Async stream: a blocking read on the current-thread test runtime would
    // starve the server that is meant to answer.
    let mut stuck = tokio::net::TcpStream::connect(addr).await.unwrap();
    let body = serde_json::json!({ "topics": { "topic": {} } }).to_string();
    stuck
        .write_all(
            format!(
                "POST /blips/get HTTP/1.1\r\n\
                 Host: localhost\r\n\
                 Content-Type: application/json\r\n\
                 Content-Length: {}\r\n\
                 \r\n\
                 {body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    stuck.read_exact(&mut [0u8; 8192]).await.unwrap();

    // Let the server fill its send buffer and block on the write.
    tokio::time::sleep(Duration::from_millis(500)).await;

    let _dir = stop_server(
        server,
        "shutdown never completed: a write-stuck connection blocked it",
    )
    .await;

    init_db(db_path)
        .expect("db still held by the write-stuck connection: a hub restart cannot reopen it");
    drop(stuck);
}

/// A client that stalls partway through its request
/// headers is never dispatched, so neither the abort middleware nor the body
/// timeout ever sees it; its connection task keeps the db open past shutdown.
#[tokio::test]
async fn restart_reopens_db_when_a_client_stalls_mid_headers() {
    let server = spawn_test_server(None, None).await;
    let addr = server.addr;
    let db_path = server.db_path.clone();

    let mut stuck = TcpStream::connect(addr).unwrap();
    stuck
        .write_all(b"POST /blips/get HTTP/1.1\r\nHost: localhost")
        .unwrap();
    // The head never completes; the socket stays open.

    // Let hyper read the partial head before the shutdown starts.
    tokio::time::sleep(Duration::from_millis(500)).await;

    let _dir = stop_server(
        server,
        "shutdown never completed: a header-stalled connection blocked it",
    )
    .await;

    init_db(db_path)
        .expect("db still held by the header-stalled connection: a hub restart cannot reopen it");
    drop(stuck);
}

/// Control for the residual repros: once the stalled client's socket dies, the
/// kernel errors the connection, its task ends, and the db is released.
#[tokio::test]
async fn restart_reopens_db_once_the_stalled_client_disconnects() {
    let server = spawn_test_server(None, None).await;
    let addr = server.addr;
    let db_path = server.db_path.clone();

    let mut stuck = TcpStream::connect(addr).unwrap();
    stuck
        .write_all(b"POST /blips/get HTTP/1.1\r\nHost: localhost")
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;

    let _dir = stop_server(
        server,
        "shutdown never completed: a header-stalled connection blocked it",
    )
    .await;
    drop(stuck);

    // The stuck connection is reaped asynchronously once its socket dies.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match init_db(db_path.clone()) {
            Ok(_) => break,
            Err(_) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(50)).await
            }
            Err(err) => panic!("db never released after the stalled client disconnected: {err}"),
        }
    }
}

/// A client stalled mid-headers must not hold the connection open while the
/// server keeps running: the header read timeout closes it.
#[tokio::test]
async fn a_stalled_header_read_is_closed_while_the_server_runs() {
    let server = spawn_test_server(
        None,
        Some(mailbox_server::ServerConfig {
            header_read_timeout: Duration::from_secs(1),
            ..Default::default()
        }),
    )
    .await;

    let mut stuck = tokio::net::TcpStream::connect(server.addr).await.unwrap();
    stuck
        .write_all(b"POST /blips/get HTTP/1.1\r\nHost: localhost")
        .await
        .unwrap();
    // The head never completes.

    // The server writes nothing for an incomplete head, so the first thing to
    // happen on the connection is the close itself: EOF or a reset.
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        let mut buf = [0u8; 64];
        match stuck.read(&mut buf).await {
            Ok(0) | Err(_) => (),
            Ok(_) => panic!("server answered an incomplete request"),
        }
    })
    .await;
    assert!(
        closed.is_ok(),
        "server never closed the stalled-header connection"
    );

    let response = reqwest::Client::new()
        .get(format!("http://{}/health", server.addr))
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success());

    assert_shutdown_completes(server, "shutdown blocked after a stalled header read").await;
}
