//! Reproduction for <https://github.com/dash-chat/dash-chat/issues/830>: a
//! client that vanishes mid-upload (dead Wi-Fi: no FIN/RST ever arrives) must
//! not hold the server's graceful shutdown hostage forever.

use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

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

#[tokio::test]
async fn graceful_shutdown_completes_when_an_upload_hangs() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("mailbox.redb");
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        if let Err(err) = mailbox_server::spawn_server(
            db_path,
            listener,
            None,
            None,
            None,
            *dashchat_utils::NETWORK_ID,
            None,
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

    // A client that starts a blob upload and then vanishes mid-body without
    // closing the connection. Chunked encoding, so no content-length limit
    // can reject the request upfront: one full chunk goes out, the next chunk
    // header never arrives, and the socket stays open.
    let mut hanged = TcpStream::connect(addr).unwrap();
    hanged
        .write_all(
            b"POST /blobs/upload HTTP/1.1\r\n\
              Host: localhost\r\n\
              Content-Type: application/octet-stream\r\n\
              Transfer-Encoding: chunked\r\n\
              \r\n\
              8000\r\n",
        )
        .unwrap();
    hanged.write_all(&[7u8; 0x8000]).unwrap();

    // The connection must be mid-request when the shutdown starts: hyper
    // treats a connection whose bytes it hasn't read yet as idle and closes
    // it instantly, which is not the hang being reproduced.
    tokio::time::sleep(Duration::from_millis(500)).await;

    stop_tx.send(()).unwrap();

    // The hanged upload must not hold the shutdown hostage.
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("graceful shutdown never completed: a hanged upload connection blocks it (#830)")
        .expect("server task panicked");

    drop(hanged);
}
