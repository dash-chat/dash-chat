//! Reproduction for <https://github.com/dash-chat/dash-chat/issues/830>: a
//! client that vanishes mid-request (dead Wi-Fi: no FIN/RST ever arrives) must
//! not hold the server's graceful shutdown hostage forever.

use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use mailbox_server::{spawn_server, BlobSync, ServerConfig};

struct TestServer {
    addr: SocketAddr,
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

async fn spawn_test_server(blob_sync: Option<BlobSync>) -> TestServer {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("mailbox.redb");
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        if let Err(err) = spawn_server(
            db_path,
            listener,
            *dashchat_utils::NETWORK_ID,
            Some(ServerConfig {
                blob_sync,
                ..ServerConfig::default()
            }),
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
    let server = spawn_test_server(None).await;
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
    let server = spawn_test_server(None).await;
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
    let server = spawn_test_server(Some(blob_sync)).await;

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
