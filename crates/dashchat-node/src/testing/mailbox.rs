use mailbox_client::{
    FetchRequest, FetchResponse, MailboxClient, MailboxId, PublishResponse,
    backends::mem::{MemMailbox, MemMailboxClient},
    backends::toy::{ToyMailboxClient, fetch_mailbox_health},
};
use std::sync::{Arc, Mutex as StdMutex};

use crate::mailbox::MailboxOperation;

/// A mailbox for tests, built by [`TestMailbox::from_env`]: an in-memory
/// mailbox by default, a standalone in-process mailbox server when
/// `DASHCHAT_SPAWN_LOCAL_MAILBOX` is set, or a cloud mailbox when `MAILBOX_URL`
/// names a deployment environment.
#[derive(Clone)]
pub enum TestMailbox {
    Mem(MemMailbox<MailboxOperation>),
    Cloud { url: String },
    Local(Arc<LocalMailbox>),
}

/// A standalone mailbox server spawned in-process for the duration of a test,
/// owning its own iroh endpoint and blob store under a temp dir (created on the
/// fly, exactly like a cloud instance). Dropping it stops the server task and
/// deletes the temp dir.
pub struct LocalMailbox {
    url: String,
    _dir: tempfile::TempDir,
    stop_signal: StdMutex<Option<tokio::sync::oneshot::Sender<()>>>,
    task: StdMutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Drop for LocalMailbox {
    fn drop(&mut self) {
        if let Some(stop) = self.stop_signal.lock().unwrap().take() {
            let _ = stop.send(());
        }
        if let Some(task) = self.task.lock().unwrap().take() {
            task.abort();
        }
    }
}

impl TestMailbox {
    /// Builds a mailbox for the test run. When `DASHCHAT_SPAWN_LOCAL_MAILBOX`
    /// is set, spawns a standalone in-process mailbox server on a free port with
    /// its own temp storage. Otherwise falls back to `MAILBOX_URL`: unset or
    /// empty → a fresh [`MemMailbox`]; a URL → that environment's cloud mailbox.
    pub fn from_env() -> Self {
        if spawn_local_mailbox_enabled() {
            return Self::spawn_local();
        }
        match std::env::var("MAILBOX_URL")
            .ok()
            .filter(|url| !url.is_empty())
        {
            None => Self::Mem(MemMailbox::new()),
            Some(url) => Self::Cloud { url },
        }
    }

    /// Spawn a standalone mailbox server (its own endpoint + blob store, no
    /// blob-store sharing with any node) on a free port under a temp dir. No
    /// relay is configured, so the mailbox stays fully local and needs no
    /// internet access — nodes reach it over their directly-registered
    /// addresses.
    fn spawn_local() -> Self {
        let dir = tempfile::tempdir().expect("failed to create temp dir for local mailbox");
        let db_path = dir.path().join("mailbox.redb");
        let port = free_port().expect("failed to allocate a free port for local mailbox");
        let addr = format!("127.0.0.1:{port}");
        let url = format!("http://127.0.0.1:{port}");

        let (stop_signal, stop_signal_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let signal = async move {
                let _ = stop_signal_rx.await;
            };
            let listener = match tokio::net::TcpListener::bind(addr).await {
                Ok(listener) => listener,
                Err(e) => {
                    tracing::error!("Local test mailbox server could not bind: {e:?}");
                    return;
                }
            };
            if let Err(e) = mailbox_server::spawn_server(
                db_path,
                listener,
                *dashchat_utils::NETWORK_ID,
                None,
                signal,
            )
            .await
            {
                tracing::error!("Local test mailbox server failed: {e:?}");
            }
        });

        Self::Local(Arc::new(LocalMailbox {
            url,
            _dir: dir,
            stop_signal: StdMutex::new(Some(stop_signal)),
            task: StdMutex::new(Some(task)),
        }))
    }

    /// The mailbox's id: the in-memory id, or a served mailbox's canonical id
    /// resolved from its `/health` endpoint.
    pub async fn id(&self) -> MailboxId {
        let http = dashchat_utils::http_client().unwrap();
        match self {
            Self::Mem(mb) => mb.client().id(),
            Self::Cloud { url } => fetch_mailbox_health(&http, url).await.unwrap().mailbox_id,
            Self::Local(local) => {
                fetch_mailbox_health(&http, &local.url)
                    .await
                    .unwrap()
                    .mailbox_id
            }
        }
    }

    /// A standalone client for inspecting the mailbox's contents in tests,
    /// independent of any node's registered client.
    pub async fn client(&self) -> TestMailboxClient {
        match self {
            Self::Mem(mb) => TestMailboxClient::Mem(mb.client()),
            Self::Cloud { url } => TestMailboxClient::Toy(inspection_client(url).await),
            Self::Local(local) => TestMailboxClient::Toy(inspection_client(&local.url).await),
        }
    }

    /// Registers this mailbox on a node the way the production app does: for a
    /// served mailbox, resolve its id from `/health`, add its dialing address
    /// to the node's address book, and register the node's own address back so
    /// the mailbox's blob fetcher can dial it.
    pub async fn register_on(&self, node: &crate::Node) {
        match self {
            Self::Mem(mb) => node.mailboxes.register(mb.client()).await,
            Self::Cloud { url } => register_served_mailbox(node, url).await,
            Self::Local(local) => {
                wait_for_mailbox_health(&local.url).await;
                register_served_mailbox(node, &local.url).await;
            }
        }
    }
}

/// Poll a mailbox server's `/health` endpoint until it responds, confirming the
/// server is listening before test setup tries to use it.
pub async fn wait_for_mailbox_health(url: &str) {
    let health = format!("{url}/health");
    let http = dashchat_utils::http_client().unwrap();
    for _ in 0..100 {
        if let Ok(resp) = http.get(&health).send().await {
            if resp.status().is_success() {
                return;
            }
        }
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
    }
    panic!("mailbox /health never became ready at {health}");
}

async fn inspection_client(url: &str) -> ToyMailboxClient<MailboxOperation> {
    let http = Arc::new(dashchat_utils::http_client().unwrap());
    let health = fetch_mailbox_health(&http, url).await.unwrap();
    ToyMailboxClient::new(
        health.mailbox_id,
        url,
        iroh::SecretKey::generate().public(),
        Arc::new(mailbox_client::NoopUnfetchedBlobTracker),
        mailbox_client::testing::noop_upload_lifecycle(),
        http,
    )
}

async fn register_served_mailbox(node: &crate::Node, url: &str) {
    let health = fetch_mailbox_health(&node.http_client(), url)
        .await
        .unwrap();
    node.insert_peer_addr(health.endpoint_addr.clone())
        .await
        .unwrap();
    node.mailboxes
        .register(
            ToyMailboxClient::<MailboxOperation>::new(
                health.mailbox_id.clone(),
                url,
                node.endpoint_id(),
                node.unfetched_blob_tracker(),
                node.mailboxes.upload_tracker(),
                node.http_client(),
            )
            .with_blob_reader(node.blob_reader())
            .with_blob_pusher(node.blob_pusher().await),
        )
        .await;
    node.register_with_mailbox(url).await.unwrap();
}

fn spawn_local_mailbox_enabled() -> bool {
    std::env::var("DASHCHAT_SPAWN_LOCAL_MAILBOX")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false)
}

fn free_port() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

/// Client produced by [`TestMailbox::client`], delegating to the in-memory or
/// HTTP client underneath.
#[derive(Clone)]
pub enum TestMailboxClient {
    Mem(MemMailboxClient<MailboxOperation>),
    Toy(ToyMailboxClient<MailboxOperation>),
}

#[async_trait::async_trait]
impl MailboxClient<MailboxOperation> for TestMailboxClient {
    fn id(&self) -> MailboxId {
        match self {
            Self::Mem(client) => client.id(),
            Self::Toy(client) => client.id(),
        }
    }

    fn url(&self) -> Option<String> {
        match self {
            Self::Mem(client) => client.url(),
            Self::Toy(client) => client.url(),
        }
    }

    async fn publish(
        &self,
        ops: Vec<MailboxOperation>,
    ) -> Result<PublishResponse<MailboxOperation>, anyhow::Error> {
        match self {
            Self::Mem(client) => client.publish(ops).await,
            Self::Toy(client) => client.publish(ops).await,
        }
    }

    async fn fetch(
        &self,
        request: FetchRequest<MailboxOperation>,
    ) -> Result<FetchResponse<MailboxOperation>, anyhow::Error> {
        match self {
            Self::Mem(client) => client.fetch(request).await,
            Self::Toy(client) => client.fetch(request).await,
        }
    }

    async fn has_blob(&self, hash: iroh_blobs::Hash) -> Result<bool, anyhow::Error> {
        match self {
            Self::Mem(client) => client.has_blob(hash).await,
            Self::Toy(client) => client.has_blob(hash).await,
        }
    }

    async fn announce_blob_hashes(
        &self,
        hashes: Vec<iroh_blobs::Hash>,
        expect_upload: bool,
    ) -> Result<Vec<iroh_blobs::Hash>, anyhow::Error> {
        match self {
            Self::Mem(client) => client.announce_blob_hashes(hashes, expect_upload).await,
            Self::Toy(client) => client.announce_blob_hashes(hashes, expect_upload).await,
        }
    }
}
