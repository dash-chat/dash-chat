use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dashchat_utils::blob_sync::MAX_BLOB_BYTES;
use futures::StreamExt;
use iroh::endpoint::presets;
use iroh::protocol::Router;
use iroh_blobs::provider::events::{
    EventMask as IrohBlobsEventMask, EventSender as IrohBlobsEventSender, ProviderMessage,
    RequestMode as IrohBlobsRequestMode, RequestUpdate,
};
use p2panda_net::NetworkId;
use tokio::task::JoinHandle;

/// Tag-name prefix marking a stored blob the server is responsible for GCing.
/// The fetch time (unix seconds, zero-padded for lexical order) is embedded so
/// `expire_blob_tags` can drop tags past the retention window.
const BLOB_TAG_PREFIX: &str = "mailbox/";
/// Retention for stored blobs, matching the 7-day blip retention in cleanup.rs.
const BLOB_RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How often iroh sweeps untagged blobs and how often we expire stale tags.
const BLOB_GC_INTERVAL: Duration = Duration::from_secs(60 * 60);
#[derive(Clone)]
pub struct BlobSync {
    pub blobs: iroh_blobs::BlobsProtocol,
    /// The iroh endpoint blobs are served from. Held both to keep a
    /// standalone server's endpoint alive and to read its live [`EndpointAddr`]
    /// (relay + direct addresses) for the `/health` response so clients can
    /// dial this mailbox by its EndpointId. In the shared model this is a clone
    /// of the in-process node's endpoint.
    endpoint: iroh::Endpoint,
    /// True when this BlobSync owns its blob store (standalone server) and is
    /// therefore responsible for GCing stored blobs. False when sharing an
    /// in-process node's store, where the node owns blob lifecycle.
    enable_gc: bool,
    /// Held only when this BlobSync owns its iroh endpoint (standalone server).
    /// `None` when sharing an in-process node's endpoint, in which case the
    /// node keeps the router and blob store alive.
    _router: Option<Router>,
}

impl BlobSync {
    /// Build a standalone mailbox BlobSync that owns its own iroh endpoint and
    /// blob store. When `relay_url` is set the endpoint registers with that
    /// relay so it is reachable behind NAT and its advertised [`EndpointAddr`]
    /// includes the relay; the call waits (bounded) for the relay connection so
    /// the first `/health` response carries a complete address. Only peers on
    /// `network_id` can transfer blobs with it.
    pub async fn new(
        secret_key: iroh::SecretKey,
        root: PathBuf,
        relay_url: Option<iroh::RelayUrl>,
        network_id: NetworkId,
    ) -> anyhow::Result<Self> {
        let mut builder = iroh::Endpoint::builder(presets::Minimal).secret_key(secret_key);
        let has_relay = relay_url.is_some();
        if let Some(relay_url) = relay_url {
            builder = builder.relay_mode(iroh::RelayMode::Custom(iroh::RelayMap::from_iter([
                relay_url,
            ])));
        }
        let endpoint = builder.bind().await?;

        // `endpoint.addr()` only includes the relay once the endpoint has
        // connected to it, so wait for that before serving `/health`. Bounded
        // so an unreachable relay can't block server startup indefinitely.
        // Skipped when no relay is configured (e.g. tests): with the `Minimal`
        // preset there is no default relay, so `online()` would never resolve.
        dashchat_utils::endpoint::wait_endpoint_online(
            has_relay,
            &endpoint,
            Duration::from_secs(10),
        )
        .await?;

        let db_path = root.join("blobs.db");
        let mut options = iroh_blobs::store::fs::options::Options::new(&root);
        options.gc = Some(iroh_blobs::store::GcConfig {
            interval: BLOB_GC_INTERVAL,
            add_protected: None,
        });
        let mixed_alpn =
            p2panda_net::hash_protocol_id_with_network_id(iroh_blobs::ALPN, network_id);
        let store = iroh_blobs::store::fs::FsStore::load_with_opts(db_path, options).await?;
        // Accept blob pushes: iroh-blobs disables them by default because they
        // write to the store. Pushed data is chunk-validated against the
        // requested hash, but lands untagged — InterceptLog lets the push
        // handler retention-tag each blob as its push completes, or the
        // retention GC would reclaim it on the next sweep.
        let mask = IrohBlobsEventMask {
            push: IrohBlobsRequestMode::InterceptLog,
            ..IrohBlobsEventMask::DEFAULT
        };
        let (events_tx, events_rx) = IrohBlobsEventSender::channel(32, mask);
        let blobs = iroh_blobs::BlobsProtocol::new(&store, Some(events_tx));
        let router = Router::builder(endpoint.clone())
            .accept(mixed_alpn, blobs.clone())
            .spawn();

        let this = Self {
            blobs,
            endpoint,
            enable_gc: true,
            _router: Some(router),
        };
        this.spawn_push_handler(events_rx);
        Ok(this)
    }

    /// Build a mailbox BlobSync that shares an existing iroh endpoint and blob
    /// store (the in-process node's) instead of creating its own. Relayed blobs
    /// land in the shared store and are served by the node's existing protocol,
    /// so the mailbox's EndpointId is the node's EndpointId and its advertised
    /// `EndpointAddr` is the node's.
    pub fn shared(blobs: iroh_blobs::BlobsProtocol, endpoint: iroh::Endpoint) -> Self {
        Self {
            blobs,
            endpoint,
            enable_gc: false,
            _router: None,
        }
    }

    pub fn endpoint_id(&self) -> iroh::EndpointId {
        self.endpoint.id()
    }

    /// The endpoint blobs are served from; clients pushing to this mailbox
    /// dial it.
    pub fn endpoint(&self) -> &iroh::Endpoint {
        &self.endpoint
    }

    /// The endpoint's current dialing address (relay + direct addresses),
    /// served via `/health` so clients can reach this mailbox by its EndpointId.
    pub fn endpoint_addr(&self) -> iroh::EndpointAddr {
        self.endpoint.addr()
    }

    /// Whether `hash` currently carries a `mailbox/` retention tag.
    #[cfg(feature = "test_utils")]
    pub async fn has_retention_tag_for_test(&self, hash: iroh_blobs::Hash) -> bool {
        let tags = self.blobs.store().tags();
        let Ok(mut stream) = tags.list_prefix(BLOB_TAG_PREFIX.as_bytes()).await else {
            return false;
        };
        while let Some(info) = stream.next().await {
            if info.is_ok_and(|info| info.hash == hash) {
                return true;
            }
        }
        false
    }

    /// Consume push-request events: authorize every push (the mask enables
    /// them, so an unanswered authorization would hang the pusher) and, for
    /// each one that completes, run the arrival tail. Without the tag, the
    /// retention GC would reclaim a pushed blob the mailbox keeps reporting
    /// as held.
    fn spawn_push_handler(&self, mut rx: tokio::sync::mpsc::Receiver<ProviderMessage>) {
        let this = self.clone();
        tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                let ProviderMessage::PushRequestReceived(msg) = msg else {
                    continue;
                };
                let hash = msg.inner.request.hash;
                if msg.tx.send(Ok(())).await.is_err() {
                    continue;
                }
                let this = this.clone();
                let mut updates = msg.rx;
                tokio::spawn(async move {
                    // Latch, don't track the last event: a Completed means the
                    // import finished, whatever the stream does afterwards.
                    let mut completed = false;
                    while let Ok(Some(update)) = updates.recv().await {
                        if matches!(update, RequestUpdate::Completed(_)) {
                            completed = true;
                        }
                    }
                    if completed {
                        this.finish_push(hash).await;
                    }
                });
            }
        });
    }

    /// Arrival tail for a completed push, matching the HTTP upload's:
    /// retention-tag the blob. Blobs over [`MAX_BLOB_BYTES`] are left untagged
    /// for the GC to sweep — the same cap the HTTP upload rejects outright. The transfer itself can't be capped: a push request
    /// carries no size, and iroh-blobs emits no abortable progress events for
    /// pushes.
    async fn finish_push(&self, hash: iroh_blobs::Hash) {
        let size = match self.blobs.store().status(hash).await {
            Ok(iroh_blobs::api::proto::BlobStatus::Complete { size }) => size,
            _ => return,
        };
        if size > MAX_BLOB_BYTES {
            tracing::warn!(%hash, size, "pushed blob exceeds size cap; leaving it for the GC");
            return;
        }
        self.protect_blob(hash).await;
    }

    /// Store a blob a client pushed directly (via `/blobs/upload`) and protect it
    /// for the retention window, returning its computed hash. Pushed and fetched
    /// blobs are tagged the same way so GC treats them alike. `add_bytes` streams
    /// the data into the store (although each blob is fully loaded into memory)
    /// and yields a temp tag; we swap that for a retention tag before dropping
    /// it so the blob is never left untagged.
    pub async fn store_pushed_blob(&self, data: bytes::Bytes) -> anyhow::Result<iroh_blobs::Hash> {
        let temp_tag = self.blobs.add_bytes(data).temp_tag().await?;
        let hash = temp_tag.hash();
        self.protect_blob(hash).await;
        drop(temp_tag);
        Ok(hash)
    }

    /// Tag a freshly stored blob so iroh's GC keeps it; the tag name embeds the
    /// fetch time so [`expire_blob_tags`] can drop it after the retention window.
    /// No-op when sharing an in-process node's store (the node owns lifecycle).
    async fn protect_blob(&self, hash: iroh_blobs::Hash) {
        if !self.enable_gc {
            return;
        }
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let name = format!("{BLOB_TAG_PREFIX}{secs:020}/{hash}");
        if let Err(err) = self.blobs.store().tags().set(name, hash).await {
            tracing::warn!(%hash, ?err, "failed to tag stored blob for retention");
        }
    }

    /// Spawn the loop that expires stored-blob tags past the retention window;
    /// iroh's background GC then reclaims the now-untagged blobs. Returns `None`
    /// when sharing a node's store (the node owns blob lifecycle).
    pub fn spawn_blob_gc_task(&self) -> Option<JoinHandle<()>> {
        if !self.enable_gc {
            return None;
        }
        let blobs = self.blobs.clone();
        Some(tokio::spawn(async move {
            let mut interval = tokio::time::interval(BLOB_GC_INTERVAL);
            loop {
                interval.tick().await;
                if let Err(err) = expire_blob_tags(&blobs).await {
                    tracing::error!(?err, "failed to expire stored blob tags");
                }
            }
        }))
    }
}

/// Delete stored-blob tags older than [`BLOB_RETENTION`] so iroh's GC reclaims
/// the underlying blobs on its next sweep.
async fn expire_blob_tags(blobs: &iroh_blobs::BlobsProtocol) -> anyhow::Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let cutoff = now.saturating_sub(BLOB_RETENTION.as_secs());
    let tags = blobs.store().tags();
    let mut stream = tags.list_prefix(BLOB_TAG_PREFIX.as_bytes()).await?;
    let mut expired = Vec::new();
    while let Some(info) = stream.next().await {
        let info = info?;
        if tag_fetch_secs(info.name.as_ref()).is_some_and(|secs| secs < cutoff) {
            expired.push(info.name);
        }
    }
    for name in expired {
        tags.delete(name).await?;
    }
    Ok(())
}

/// Parse the embedded fetch time (unix seconds) from a `mailbox/<secs>/<hash>` tag.
fn tag_fetch_secs(name: &[u8]) -> Option<u64> {
    let name = std::str::from_utf8(name).ok()?;
    name.strip_prefix(BLOB_TAG_PREFIX)?
        .split('/')
        .next()?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The push arrival tail matches the HTTP upload's: the blob is
    /// retention-tagged.
    #[tokio::test]
    async fn finish_push_tags_the_blob() {
        let dir = tempfile::tempdir().unwrap();
        let sync = BlobSync::new(
            iroh::SecretKey::generate(),
            dir.path().join("blobs"),
            None,
            *dashchat_utils::NETWORK_ID,
        )
        .await
        .unwrap();

        // The state a push arrives into: the blob in the store but untagged.
        let tt = sync
            .blobs
            .add_bytes(bytes::Bytes::from_static(b"pushed blob"))
            .temp_tag()
            .await
            .unwrap();
        let pushed = tt.hash();
        drop(tt);

        sync.finish_push(pushed).await;

        assert!(sync.has_retention_tag_for_test(pushed).await);
    }

    #[tokio::test]
    async fn endpoint_id_matches_secret_key() {
        let dir = tempfile::tempdir().unwrap();
        let key = iroh::SecretKey::generate();
        let expected = key.public();
        let bs = BlobSync::new(
            key,
            dir.path().to_path_buf(),
            None,
            *dashchat_utils::NETWORK_ID,
        )
        .await
        .unwrap();
        assert_eq!(bs.endpoint_id(), expected);
    }

    #[test]
    fn tag_fetch_secs_round_trips_protect_blob_format() {
        let secs = 1_700_000_000u64;
        let name = format!(
            "{BLOB_TAG_PREFIX}{secs:020}/{}",
            iroh_blobs::Hash::new([7; 32])
        );
        assert_eq!(tag_fetch_secs(name.as_bytes()), Some(secs));
        assert_eq!(tag_fetch_secs(b"other/123/abc"), None);
    }
}
