use std::collections::HashMap;
use std::fmt::Debug;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use aliased::Aliasing;
use derive_more::derive::From;
use futures::future::{BoxFuture, Shared, join};
use futures::{FutureExt, Stream, StreamExt};
use p2panda::network::NetworkError;
use p2panda::node::{CreateSpaceError, CreateStreamError, SubscribeSpaceError};
use p2panda::operation::{Header, Operation};
use p2panda::spaces::{PendingSpace, PublishSpaceError, SpaceSubscription};
use p2panda::streams::{
    EphemeralStreamPublisher, EphemeralStreamSubscription, ImportError, ProcessedOperation,
    PublishError, Source, StreamEvent, StreamFrom, StreamPublisher, StreamSubscription,
};
use p2panda::{Hash, NodeId, RelayUrl, Topic};
use p2panda_core::Timestamp;
use p2panda_core::traits::Digest;
use p2panda_encryption::crypto::xchacha20::XAeadNonce;
use p2panda_encryption::data_scheme::GroupSecretId;
use p2panda_spaces::{SecretsError, SpaceSecrets};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::select;
use tokio::sync::{RwLockReadGuard, mpsc, oneshot};
use tokio::task::JoinSet;
use tokio_stream::StreamMap;
use tracing::{error, warn};

use crate::stores::SpaceType;
use crate::{ChatPayload, DeviceGroupPayload, InboxPayload, Payload};

/// What a topic's operations carry.
pub trait Body: Serialize + DeserializeOwned + Debug + Clone + Send + Sync + 'static {}

impl<M> Body for M where M: Serialize + DeserializeOwned + Debug + Clone + Send + Sync + 'static {}

const SPACE_JOIN_TIMEOUT: Duration = Duration::from_secs(30);

type JoinedSpace<M> = Shared<BoxFuture<'static, Option<Arc<p2panda::spaces::Space<M>>>>>;

/// A space we created or subscribed to.
///
/// The topic publisher is available from the start, so operations can be imported into the
/// topic before we are admitted. The space API itself (`run`) waits for p2panda to report us
/// joined, which for a subscribed space happens once the admitting control messages arrive.
#[derive(Clone)]
pub struct Space<M: Body> {
    topic: Topic,
    tx: StreamPublisher<M>,
    joined: JoinedSpace<M>,
}

impl<M: Body> Space<M> {
    pub fn created(topic: Topic, space: p2panda::spaces::Space<M>) -> Self {
        Self {
            topic,
            tx: space.publisher().clone(),
            joined: futures::future::ready(Some(Arc::new(space)))
                .boxed()
                .shared(),
        }
    }

    pub fn pending(topic: Topic, space: PendingSpace<M>) -> Self {
        Self {
            topic,
            tx: space.publisher().clone(),
            joined: async move {
                match space.joined().await {
                    Ok(space) => Some(Arc::new(space)),
                    Err(err) => {
                        warn!(topic = ?topic.aliased(), ?err, "waiting to join space failed");
                        None
                    }
                }
            }
            .boxed()
            .shared(),
        }
    }

    pub fn publisher(&self) -> &StreamPublisher<M> {
        &self.tx
    }

    /// Wait, for as long as it takes, until p2panda reports us joined.
    pub async fn joined(&self) -> Result<(), StreamsError> {
        match self.joined.clone().await {
            Some(_) => Ok(()),
            None => Err(StreamsError::SpaceNotJoined(self.topic)),
        }
    }

    /// Run a Space function on its own task and await it.
    ///
    /// p2panda's state futures are deep and can easily overflow the stack.
    /// Therefore, we require any state operation to be run on its own task.
    pub async fn run<T, E, F>(
        &self,
        f: impl FnOnce(Arc<p2panda::spaces::Space<M>>) -> F + Send + 'static,
    ) -> Result<Result<T, E>, StreamsError>
    where
        T: Send + 'static,
        E: Send + 'static,
        F: Future<Output = Result<T, E>> + Send + 'static,
    {
        let space = tokio::time::timeout(SPACE_JOIN_TIMEOUT, self.joined.clone())
            .await
            .ok()
            .flatten()
            .ok_or(StreamsError::SpaceNotJoined(self.topic))?;
        Ok(tokio::spawn(async move { f(space).await }).await?)
    }
}

/// The ciphertext of a message published into a space.
pub(crate) struct EncryptedMessage {
    pub group_secret_id: GroupSecretId,
    pub nonce: XAeadNonce,
    pub ciphertext: Vec<u8>,
}

/// Why the payload of an operation published into a space can not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub(crate) enum Unreadable {
    /// Expected while the space's key agreement lags behind its messages.
    #[error("we do not hold the secret this payload was encrypted with (yet)")]
    SecretMissing,

    /// Permanent: the ciphertext is corrupt, or was not encrypted with the secret it names.
    #[error("the payload does not decrypt with the secret it names")]
    DecryptionFailed,
}

impl EncryptedMessage {
    fn decrypt(&self, secrets: &SpaceSecrets<'_>) -> Result<Vec<u8>, Unreadable> {
        match secrets.decrypt(self.group_secret_id, self.nonce, &self.ciphertext) {
            Ok(plaintext) => Ok(plaintext),
            Err(SecretsError::UnknownSecret(_)) => Err(Unreadable::SecretMissing),
            Err(err) => {
                error!(?err, "failed to decrypt a space message");
                Err(Unreadable::DecryptionFailed)
            }
        }
    }
}

pub(crate) type ProcessedTx = oneshot::Sender<Result<Header, ProcessorError>>;
type ProcessedRx = oneshot::Receiver<Result<Header, ProcessorError>>;

/// Something [`Drain::next`] hands to the application processor.
pub enum ProcessorEvent<M> {
    /// An operation ready for application processing. `processed_tx` is set when a local
    /// `publish` is awaiting it, and must be resolved once processing is done.
    Operation {
        operation: ProcessedOperation<M>,
        source: Source,
        processed_tx: Option<ProcessedTx>,
    },

    ImportFailed {
        topic: Topic,
        error: ImportError,
    },

    /// A stored operation of `topic` could not be processed.
    Unprocessed {
        topic: Topic,
        hash: Hash,
    },

    /// A space's membership changed.
    SpaceMembersChanged {
        topic: Topic,
    },

    /// A group-auth operation on `topic`'s space was processed.
    GroupMembershipOp {
        topic: Topic,
        header: Header,
    },
}

/// The p2panda node behind every topic stream, and what it offers whatever a topic's
/// operations carry.
pub struct P2panda {
    /// Taken by [`TopicStreams::shutdown`]: dropping it stops p2panda's network actors, which
    /// share the operation store's pool.
    node: tokio::sync::RwLock<Option<p2panda::Node>>,
}

impl P2panda {
    pub(crate) fn new(node: p2panda::Node) -> Arc<Self> {
        Arc::new(Self {
            node: tokio::sync::RwLock::new(Some(node)),
        })
    }

    #[deprecated = "direct p2panda node access is bad encapsulation for P2panda (private access is fine, public access needs to be removed)"]
    pub(crate) async fn with_node<T>(
        &self,
        f: impl AsyncFnOnce(&p2panda::Node) -> T,
    ) -> Result<T, StreamsError> {
        let node = RwLockReadGuard::try_map(self.node.read().await, Option::as_ref)
            .map_err(|_| StreamsError::ShutDown)?;
        Ok(Box::pin(f(&node)).await)
    }

    /// Decrypt messages published into a space, with the secrets p2panda holds for it.
    /// Works for a space we have left as well.
    //
    // TODO: once we have a projection of valid, processed operations that caches their plaintext,
    // we can afford to decrypt one message at a time instead of in a batch, which simplifies
    // the logic and types.
    pub(crate) async fn decrypt_messages(
        &self,
        space: Topic,
        messages: Vec<EncryptedMessage>,
    ) -> anyhow::Result<Vec<Result<Vec<u8>, Unreadable>>> {
        #[allow(deprecated)]
        self.with_node(async |node| {
            let manager = node.spaces_manager();
            // A space's messages can reach us before the control messages that create it.
            if !manager.has_space(space).await? {
                return Ok(vec![Err(Unreadable::SecretMissing); messages.len()]);
            }
            let space = manager.space(space).created().await?;
            let plaintexts = space
                .with_secrets(|secrets| {
                    messages
                        .iter()
                        .map(|message| message.decrypt(secrets))
                        .collect()
                })
                .await?;
            Ok(plaintexts)
        })
        .await?
    }

    /// Open an ephemeral (gossip-only) stream on a topic.
    pub(crate) async fn ephemeral_stream<E>(
        &self,
        topic: Topic,
    ) -> Result<(EphemeralStreamPublisher<E>, EphemeralStreamSubscription<E>), StreamsError>
    where
        E: Serialize + for<'a> Deserialize<'a>,
    {
        Ok(self
            .with_node(async |node| node.ephemeral_stream(topic).await)
            .await??)
    }

    pub(crate) async fn register_bootstrap(
        &self,
        node_id: NodeId,
        relay_url: RelayUrl,
    ) -> Result<(), StreamsError> {
        // insert_node_addr replaces the whole entry, which would drop the LAN addresses of a peer
        // we already know and leave it undialable while offline.
        let addr = iroh::EndpointAddr::new(p2panda_net::utils::from_verifying_key(node_id))
            .with_relay_url(relay_url);
        let known = self
            .with_node(async |node| node.node_addr_known(&addr).await)
            .await??;
        if known {
            return Ok(());
        }
        self.with_node(async |node| node.insert_node_addr(addr).await)
            .await??;
        Ok(())
    }

    /// Insert (or refresh) a peer's dialing address in the p2panda address book.
    ///
    /// Always overwrites any existing entry: `insert_node_addr` replaces the
    /// whole `NodeInfo`, resetting its metrics, so an entry marked "stale" by an
    /// earlier failed dial — which `AddressBookDiscovery` then refuses to
    /// resolve, leaving the peer undialable and, since the address book is
    /// persisted, staying that way across restarts — is refreshed and becomes
    /// dialable again. Callers only ever pass mailbox `/health` self-addresses
    /// and addresses a user's opt-in local mailbox forwards, so there is no
    /// untrusted address here to guard an existing entry against.
    //
    // KNOWN LIMITATION: a malicious client that registered this endpoint
    // before p2panda discovered it via mDNS/gossip can continue to inject
    // undialable addresses here (griefing). We cannot detect the upgrade
    // from mailbox-discovered to node-discovered without a
    // p2panda discovery hook;
    // the iroh QUIC handshake prevents data from flowing to the wrong peer,
    // so the worst case is wasted dial attempts.
    pub(crate) async fn register_peer_addr(
        &self,
        addr: iroh::EndpointAddr,
    ) -> Result<(), StreamsError> {
        self.with_node(async |node| node.insert_node_addr(addr).await)
            .await??;
        Ok(())
    }
}

/// Per-topic p2panda streams.
///
/// This is a thin wrapper around the p2panda node API which holds all publish handles.
/// Every subscription stream is merged into the [`Drain`], which is created at the same
/// time as `Streams`.
pub struct TopicStreams<M: Body> {
    p2panda: Arc<P2panda>,

    /// Prefix for each topic stream's ack cursor name. `None` uses p2panda's
    /// default per-topic cursor (`"{topic}"`);
    stream_cursor_prefix: Option<String>,

    /// All publishing channel senders.
    ///
    /// Held across opening a new topic's stream so two callers racing on the same new topic
    /// can't open it twice.
    publishers: tokio::sync::Mutex<HashMap<Topic, Publisher<M>>>,

    /// Senders for locally authored operations awaiting application processing, keyed by
    /// operation hash. When the operation has been fully processed, we remove the sender from
    /// the map and fire its signal.
    in_process: Arc<std::sync::Mutex<HashMap<Hash, ProcessedTx>>>,

    drain_tx: mpsc::UnboundedSender<DrainCommand<M>>,

    shut_down: AtomicBool,
}

#[derive(Clone, From)]
pub enum Publisher<M: Body> {
    Stream(StreamPublisher<M>),
    Space(Space<M>),
}

impl<M: Body> Publisher<M> {
    pub fn tx(&self) -> &StreamPublisher<M> {
        match self {
            Publisher::Stream(tx) => tx,
            Publisher::Space(space) => space.publisher(),
        }
    }
}

pub enum Subscriber<M> {
    Stream(StreamSubscription<M>),
    Space(SpaceSubscription<M>),
}

impl<M: Body> Stream for Subscriber<M> {
    type Item = StreamEvent<M>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match &mut *self {
            Subscriber::Stream(stream) => stream.poll_next_unpin(cx),
            Subscriber::Space(space) => space.poll_next_unpin(cx),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Subscriber::Stream(stream) => stream.size_hint(),
            Subscriber::Space(space) => space.size_hint(),
        }
    }
}

#[derive(Clone)]
enum StreamIntent {
    JoinSpace,
    SubscribeStream,
    ExistingOnly,
}

enum DrainCommand<M: Body> {
    Subscribe(Topic, Subscriber<M>),
    Unsubscribe(Topic),
    Import {
        topic: Topic,
        publisher: Publisher<M>,
        stream: Pin<Box<dyn Stream<Item = Operation> + Send>>,
    },
}

impl<M: Body> TopicStreams<M> {
    pub(crate) fn new(
        p2panda: Arc<P2panda>,
        stream_cursor_prefix: Option<String>,
    ) -> (Self, TopicDrain<M>) {
        let (drain_tx, command_rx) = mpsc::unbounded_channel();
        let processed = Arc::new(std::sync::Mutex::new(HashMap::new()));

        let drain = TopicDrain {
            streams: Default::default(),
            processed: processed.clone(),
            command_rx,
            import_tasks: JoinSet::new(),
        };

        let streams = Self {
            p2panda,
            stream_cursor_prefix,
            publishers: Default::default(),
            in_process: processed,
            drain_tx,
            shut_down: AtomicBool::new(false),
        };

        (streams, drain)
    }

    /// The cursor `topic`'s stream or space is subscribed under: `"{prefix}:{topic}"`, or the
    /// topic itself (p2panda's default) when there is no prefix.
    fn cursor_name(&self, topic: Topic) -> Option<String> {
        self.stream_cursor_prefix
            .as_ref()
            .map(|prefix| format!("{prefix}:{topic}"))
    }

    /// Open a topic stream, tracking its ack cursor under a per-topic name. With
    /// a cursor prefix set (the iOS push extension) the name is
    /// `"{prefix}:{topic}"`, so each topic keeps its own cursor while staying
    /// distinct from the app's default `"{topic}"` cursor: the two processes
    /// share one database and must not advance each other's cursors.
    async fn open_stream(
        &self,
        topic: Topic,
    ) -> Result<(StreamPublisher<M>, StreamSubscription<M>), StreamsError> {
        let cursor_name = self.cursor_name(topic);
        Ok(self
            .p2panda
            .with_node(async |node| {
                node.stream_from(topic, StreamFrom::Frontier, cursor_name)
                    .await
            })
            .await??)
    }

    /// Whether `topic` has a stream or a space here.
    async fn holds(&self, topic: Topic) -> bool {
        self.publishers.lock().await.contains_key(&topic)
    }

    fn ensure_node(&self) -> Result<(), StreamsError> {
        if self.shut_down.load(Ordering::Acquire) {
            Err(StreamsError::ShutDown)
        } else {
            Ok(())
        }
    }

    /// The topic's publisher, creating the stream/space if this is the first use of the topic.
    ///
    /// Returns whether the stream was newly created.
    async fn publisher(
        &self,
        topic: Topic,
        space: StreamIntent,
    ) -> Result<(Publisher<M>, bool), StreamsError> {
        self.ensure_node()?;
        let mut pubs = self.publishers.lock().await;
        if let Some(sub) = pubs.get(&topic) {
            return Ok((sub.clone(), false));
        }

        let (publisher, subscriber) = match space {
            StreamIntent::JoinSpace => {
                let cursor_name = self.cursor_name(topic);
                let (space, subscriber) = self
                    .p2panda
                    .with_node(async |node| {
                        node.space_from(topic, StreamFrom::Frontier, cursor_name)
                            .await
                    })
                    .await??;
                (
                    Publisher::Space(Space::pending(topic, space)),
                    Subscriber::Space(subscriber),
                )
            }
            StreamIntent::SubscribeStream => {
                let (tx, rx) = self.open_stream(topic).await?;
                (Publisher::Stream(tx), Subscriber::Stream(rx))
            }
            StreamIntent::ExistingOnly => return Err(StreamsError::NotSubscribed(topic)),
        };

        pubs.insert(topic, publisher.clone());
        self.send_to_drain(DrainCommand::Subscribe(topic, subscriber))?;
        Ok((publisher, true))
    }

    fn send_to_drain(&self, command: DrainCommand<M>) -> Result<(), StreamsError> {
        self.drain_tx
            .send(command)
            .map_err(|_| StreamsError::DrainClosed)
    }

    /// Create a space with only us in it, at an id p2panda generates.
    pub(crate) async fn create_space<K: crate::topic::TopicKind>(
        &self,
    ) -> Result<(crate::Topic<K>, Space<M>), StreamsError> {
        let mut pubs = self.publishers.lock().await;
        if self.shut_down.load(Ordering::Acquire) {
            return Err(StreamsError::ShutDown);
        }
        let (space, subscriber) = self
            .p2panda
            .with_node(async |node| node.create_space().await)
            .await??;
        let (topic, space) = self.track_created_space(&mut pubs, space, subscriber)?;
        Ok((crate::Topic::new(*topic.as_bytes()), space))
    }

    /// Create a space at an id of our choosing, as someone publishing their own
    /// create for an id that is already taken would.
    #[cfg(feature = "testing")]
    pub(crate) async fn create_space_at(
        &self,
        topic: Topic,
    ) -> Result<(Topic, Space<M>), StreamsError> {
        let mut pubs = self.publishers.lock().await;
        let (space, subscriber) = self
            .p2panda
            .with_node(async |node| node.create_space_with_id(topic).await)
            .await??;
        self.track_created_space(&mut pubs, space, subscriber)
    }

    fn track_created_space(
        &self,
        pubs: &mut HashMap<Topic, Publisher<M>>,
        space: p2panda::spaces::Space<M>,
        subscriber: SpaceSubscription<M>,
    ) -> Result<(Topic, Space<M>), StreamsError> {
        let topic = Topic::from(space.id());
        tracing::info!(topic = ?topic.aliased(), "create_space");
        let space = Space::created(topic, space);
        pubs.insert(topic, Publisher::Space(space.clone()));
        self.send_to_drain(DrainCommand::Subscribe(
            topic,
            Subscriber::Space(subscriber),
        ))?;
        Ok((topic, space))
    }

    pub(crate) async fn join_space(&self, topic: Topic) -> Result<Space<M>, StreamsError> {
        let (publisher, _) = self.publisher(topic, StreamIntent::JoinSpace).await?;
        match publisher {
            Publisher::Space(space) => Ok(space),
            Publisher::Stream(_) => Err(StreamsError::NotASpace(topic)),
        }
    }

    /// Subscribe to a topic. Returns `false` if already subscribed.
    #[tracing::instrument(skip(self), fields(topic = ?topic.aliased()))]
    pub(crate) async fn subscribe(&self, topic: Topic) -> Result<bool, StreamsError> {
        let (_, opened) = self.publisher(topic, StreamIntent::SubscribeStream).await?;
        tracing::info!(topic = ?topic.aliased(), ?opened, "topic subscribed");
        Ok(opened)
    }

    #[allow(unused)]
    pub(crate) async fn unsubscribe(&self, topic: Topic) {
        self.publishers.lock().await.remove(&topic);
        let _ = self.send_to_drain(DrainCommand::Unsubscribe(topic));
    }

    pub(crate) async fn space(&self, topic: Topic) -> Result<Space<M>, StreamsError> {
        let (publisher, _) = self.publisher(topic, StreamIntent::ExistingOnly).await?;
        match publisher {
            Publisher::Space(space) => Ok(space),
            _ => Err(StreamsError::NotSubscribed(topic)),
        }
    }

    /// Import an external stream of operations into a subscribed topic.
    pub(crate) async fn import(
        &self,
        topic: Topic,
        stream: Pin<Box<dyn Stream<Item = Operation> + Send>>,
    ) -> Result<(), StreamsError> {
        let (publisher, _) = self.publisher(topic, StreamIntent::ExistingOnly).await?;
        self.send_to_drain(DrainCommand::Import {
            topic,
            publisher,
            stream,
        })
    }

    /// Publish a payload into a subscribed topic, encrypted towards the topic's space if it
    /// has one.
    pub(crate) async fn publish(
        &self,
        topic: Topic,
        payload: M,
    ) -> Result<ProcessFuture, StreamsError> {
        let (publisher, _) = self.publisher(topic, StreamIntent::ExistingOnly).await?;
        let process_fut = match publisher {
            Publisher::Stream(tx) => self.publish_plain(&tx, "", payload).await?,
            Publisher::Space(space) => self.publish_encrypted(&space, payload, None).await?,
        };
        process_fut.hash().alias_numbered();
        Ok(process_fut)
    }

    /// Publish into a space a payload its author first wrote elsewhere, dated `timestamp`.
    pub(crate) async fn republish(
        &self,
        topic: Topic,
        payload: M,
        timestamp: Timestamp,
    ) -> Result<ProcessFuture, StreamsError> {
        let space = self.space(topic).await?;
        let process_fut = self
            .publish_encrypted(&space, payload, Some(timestamp))
            .await?;
        process_fut.hash().alias_numbered();
        Ok(process_fut)
    }

    /// Publish a payload into the sub-log at `path` of a subscribed topic instead of the
    /// topic's default log. A space keeps its own logs, so only a plain topic takes a path.
    pub(crate) async fn publish_to_path(
        &self,
        topic: Topic,
        path: &str,
        payload: M,
    ) -> Result<ProcessFuture, StreamsError> {
        let (publisher, _) = self.publisher(topic, StreamIntent::ExistingOnly).await?;
        let Publisher::Stream(tx) = publisher else {
            return Err(StreamsError::NotAPlainTopic(topic));
        };
        let process_fut = self.publish_plain(&tx, path, payload).await?;
        process_fut.hash().alias_numbered();
        Ok(process_fut)
    }

    async fn publish_plain(
        &self,
        tx: &StreamPublisher<M>,
        path: &str,
        payload: M,
    ) -> Result<ProcessFuture, StreamsError> {
        let (processed_tx, processed_rx) = oneshot::channel();
        let mut registered = None;
        // `publish_with` calls back before the operation enters the pipeline, so the entry
        // is in place before the drain can see the operation.
        let published = tx
            .publish_to_path_with(path, payload, |hash| {
                self.in_process.lock().unwrap().insert(hash, processed_tx);
                registered = Some(hash);
            })
            .await;

        match published {
            Ok(publish_fut) => Ok(ProcessFuture::new(
                publish_fut.hash(),
                publish_fut.map(|published| published.map(|_| ()).map_err(|err| err.to_string())),
                processed_rx,
            )),
            Err(err) => {
                if let Some(hash) = registered {
                    self.in_process.lock().unwrap().remove(&hash);
                }
                Err(err.into())
            }
        }
    }

    async fn publish_encrypted(
        &self,
        space: &Space<M>,
        payload: M,
        timestamp: Option<Timestamp>,
    ) -> Result<ProcessFuture, StreamsError> {
        let (processed_tx, processed_rx) = oneshot::channel();
        let in_process = self.in_process.clone();
        let published = space
            .run(move |space| async move {
                let mut registered = None;
                let before_send = |hash| {
                    in_process.lock().unwrap().insert(hash, processed_tx);
                    registered = Some(hash);
                };
                let published = match timestamp {
                    Some(timestamp) => space.publish_at_with(payload, timestamp, before_send).await,
                    None => space.publish_with(payload, before_send).await,
                };
                published.map_err(|err| (err, registered))
            })
            .await?;

        match published {
            Ok(space_fut) => Ok(ProcessFuture::new(
                space_fut.hash(),
                space_fut.map(|published| published.map_err(|err| err.to_string())),
                processed_rx,
            )),
            Err((err, registered)) => {
                // Remove the operation from the in-process map if it was registered
                // before returning.
                if let Some(hash) = registered {
                    self.in_process.lock().unwrap().remove(&hash);
                }
                Err(Box::new(err).into())
            }
        }
    }

    /// Drop every publisher and the p2panda node, refuse to open any more streams, and fail
    /// every publish still awaiting processing. Still-parked imports are aborted when the
    /// [`Drain`] is dropped.
    pub(crate) async fn shutdown(&self) {
        let mut publishers = self.publishers.lock().await;
        self.shut_down.store(true, Ordering::Release);
        publishers.clear();
        self.in_process.lock().unwrap().clear();
        self.p2panda.node.write().await.take();
    }
}

/// The streams of every topic. A topic's operations carry the body of its
/// type, so the topics are kept by what they carry: nothing else can be
/// published into a topic, and nothing else is read from it.
pub struct Streams {
    p2panda: Arc<P2panda>,
    pub(crate) chats: TopicStreams<ChatPayload>,
    pub(crate) device_groups: TopicStreams<DeviceGroupPayload>,
    pub(crate) inboxes: TopicStreams<InboxPayload>,
}

/// What [`Streams`] hands to the application processor.
pub(crate) struct Drains {
    pub chats: TopicDrain<ChatPayload>,
    pub device_groups: TopicDrain<DeviceGroupPayload>,
    pub inboxes: TopicDrain<InboxPayload>,
}

impl Streams {
    pub(crate) fn new(node: p2panda::Node, stream_cursor_prefix: Option<String>) -> (Self, Drains) {
        let p2panda = P2panda::new(node);
        let (chats, chat_drain) = TopicStreams::new(p2panda.clone(), stream_cursor_prefix.clone());
        let (device_groups, device_group_drain) =
            TopicStreams::new(p2panda.clone(), stream_cursor_prefix.clone());
        let (inboxes, inbox_drain) = TopicStreams::new(p2panda.clone(), stream_cursor_prefix);
        let streams = Self {
            p2panda,
            chats,
            device_groups,
            inboxes,
        };
        let drains = Drains {
            chats: chat_drain,
            device_groups: device_group_drain,
            inboxes: inbox_drain,
        };
        (streams, drains)
    }

    pub(crate) fn p2panda(&self) -> &Arc<P2panda> {
        &self.p2panda
    }

    /// Join the space of a topic of type `space`.
    pub(crate) async fn join_space(
        &self,
        topic: Topic,
        space: SpaceType,
    ) -> Result<(), StreamsError> {
        match space {
            SpaceType::DeviceGroup => self.device_groups.join_space(topic).await.map(|_| ()),
            SpaceType::DirectChat | SpaceType::GroupChat => {
                self.chats.join_space(topic).await.map(|_| ())
            }
        }
    }

    /// Import an external stream of operations into a subscribed topic.
    pub(crate) async fn import(
        &self,
        topic: Topic,
        stream: Pin<Box<dyn Stream<Item = Operation> + Send>>,
    ) -> Result<(), StreamsError> {
        if self.chats.holds(topic).await {
            self.chats.import(topic, stream).await
        } else if self.device_groups.holds(topic).await {
            self.device_groups.import(topic, stream).await
        } else {
            self.inboxes.import(topic, stream).await
        }
    }

    /// Publish a payload into a subscribed topic of the type that carries
    /// it, in the sub-log at `path` when one is given.
    pub(crate) async fn publish(
        &self,
        topic: Topic,
        path: Option<&str>,
        payload: Payload,
    ) -> Result<ProcessFuture, StreamsError> {
        match (payload, path) {
            (Payload::Chat(payload), None) => self.chats.publish(topic, payload).await,
            (Payload::DeviceGroup(payload), None) => {
                self.device_groups.publish(topic, payload).await
            }
            (Payload::Inbox(payload), None) => self.inboxes.publish(topic, payload).await,
            (Payload::Inbox(payload), Some(path)) => {
                self.inboxes.publish_to_path(topic, path, payload).await
            }
            (_, Some(_)) => Err(StreamsError::NotAPlainTopic(topic)),
        }
    }

    pub(crate) async fn shutdown(&self) {
        self.chats.shutdown().await;
        self.device_groups.shutdown().await;
        self.inboxes.shutdown().await;
    }
}

/// Every subscription stream merged into one, pulled by the application processor.
///
/// The application processor must never await a publish into a subscribed topic while it is
/// pulling from here: p2panda's per-topic pipeline is bounded all the way through to the
/// subscription, so such a publish can wait on the very drain it is blocking (see
/// `late_joiner_syncing_crossing_replies_can_hit_target_not_found` in `tests/reply_messages.rs`,
/// which hangs this way).
pub(crate) struct TopicDrain<M: Body> {
    /// All subscription streams.
    streams: StreamMap<Topic, Subscriber<M>>,

    processed: Arc<std::sync::Mutex<HashMap<Hash, ProcessedTx>>>,

    command_rx: mpsc::UnboundedReceiver<DrainCommand<M>>,

    /// Import tasks spawned so an import does not block the drain.
    /// Dropped with the drain, aborting any still-parked imports.
    import_tasks: JoinSet<Option<(Topic, ImportError)>>,
}

impl<M: Body> TopicDrain<M> {
    /// Wait for the next event to process, handling subscription changes in the meantime.
    ///
    /// Returns `None` once [`Streams`] has been dropped. Cancel safe.
    pub(crate) async fn next(&mut self) -> Option<ProcessorEvent<M>> {
        loop {
            select!(
                command = self.command_rx.recv() => {
                    let Some(command) = command else {
                        warn!("streams dropped, exiting drain");
                        return None;
                    };
                    self.handle_command(command);
                }
                Some((topic, event)) = self.streams.next() => {
                    if let Some(event) = self.processor_event(topic, event) {
                        return Some(event);
                    }
                }
                Some(result) = self.import_tasks.join_next() => {
                    match result {
                        Ok(Some((topic, error))) => {
                            return Some(ProcessorEvent::ImportFailed { topic, error });
                        }
                        Ok(None) => {}
                        Err(err) => error!(?err, "import task panicked"),
                    }
                }
            );
        }
    }

    fn handle_command(&mut self, command: DrainCommand<M>) {
        match command {
            DrainCommand::Subscribe(topic, rx) => {
                self.streams.insert(topic, rx);
            }
            DrainCommand::Unsubscribe(topic) => {
                self.streams.remove(&topic);
            }
            DrainCommand::Import {
                topic,
                publisher,
                stream,
            } => {
                self.spawn_import(topic, publisher, stream);
            }
        }
    }

    fn spawn_import(
        &mut self,
        topic: Topic,
        publisher: Publisher<M>,
        stream: Pin<Box<dyn Stream<Item = Operation> + Send>>,
    ) {
        self.import_tasks.spawn(async move {
            let err = publisher.tx().import(stream).await.err()?;
            error!(topic = ?topic.aliased(), ?err, "import stream failed; topic will not receive further mailbox deliveries until unsubscribed");
            Some((topic, err))
        });
    }

    /// The event to hand to the application processor, logging any system event instead.
    fn processor_event(
        &mut self,
        topic: Topic,
        event: StreamEvent<M>,
    ) -> Option<ProcessorEvent<M>> {
        match event {
            StreamEvent::Processed { operation, source } => {
                let processed_tx = self.processed.lock().unwrap().remove(&operation.id());
                Some(ProcessorEvent::Operation {
                    operation,
                    source,
                    processed_tx,
                })
            }
            StreamEvent::ProcessingFailed { event, error, .. } => {
                warn!("error processing operation: {error:?}");
                self.fail(event.hash(), format!("processing failed: {error}"));
                Some(ProcessorEvent::Unprocessed {
                    topic,
                    hash: event.hash(),
                })
            }
            StreamEvent::DecodeFailed { event, error } => {
                warn!("error decoding operation: {error:?}");
                self.fail(event.hash(), format!("decoding failed: {error}"));
                None
            }
            StreamEvent::ReplayFailed { error } => {
                warn!("error replaying stream: {error:?}");
                None
            }
            StreamEvent::AckFailed { event, error } => {
                warn!("error acking operation: {error:?}");
                self.fail(event.hash(), format!("acking failed: {error}"));
                None
            }
            StreamEvent::Space { space_id, .. } => Some(ProcessorEvent::SpaceMembersChanged {
                topic: Topic::from(space_id),
            }),
            StreamEvent::Group { event, .. } => Some(ProcessorEvent::GroupMembershipOp {
                topic,
                header: event.header().clone(),
            }),
            _ => None,
        }
    }

    /// Fail the local publish awaiting `hash`, if any.
    fn fail(&mut self, hash: Hash, reason: String) {
        if let Some(processed_tx) = self.processed.lock().unwrap().remove(&hash) {
            let _ = processed_tx.send(Err(ProcessorError::System(reason)));
        }
    }
}

/// Future which can be awaited to find out when a locally published operation has finished
/// system and application layer processing.
pub struct ProcessFuture {
    hash: Hash,
    inner: Pin<Box<dyn Future<Output = Result<Header, ProcessError>> + Send>>,
}

impl ProcessFuture {
    pub fn new(
        hash: Hash,
        published_fut: impl Future<Output = Result<(), String>> + Send + 'static,
        processed_rx: ProcessedRx,
    ) -> Self {
        let inner =
            join(published_fut, processed_rx).map(|(published, processed)| match processed {
                Ok(Ok(header)) => published.map(|()| header).map_err(ProcessError::System),
                Ok(Err(err)) => Err(ProcessError::Processor(err)),
                Err(_) => Err(ProcessError::ProcessorGone),
            });
        Self {
            hash,
            inner: Box::pin(inner),
        }
    }

    pub fn hash(&self) -> Hash {
        self.hash
    }
}

impl Future for ProcessFuture {
    type Output = Result<Header, ProcessError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.inner.poll_unpin(cx)
    }
}

#[derive(Debug, Error)]
pub enum StreamsError {
    #[error(transparent)]
    Publish(#[from] PublishError),

    #[error(transparent)]
    Subscribe(#[from] CreateStreamError),

    #[error(transparent)]
    CreateSpace(#[from] CreateSpaceError),

    #[error(transparent)]
    SubscribeSpace(#[from] SubscribeSpaceError),

    #[error(transparent)]
    Import(#[from] ImportError),

    #[error(transparent)]
    PublishSpace(#[from] Box<PublishSpaceError>),

    #[error("topic is already subscribed to as a normal stream, not a space")]
    NotASpace(Topic),

    #[error("topic is a space, which keeps its own logs")]
    NotAPlainTopic(Topic),

    #[error("topic must be subscribed to first")]
    NotSubscribed(p2panda::Topic),

    #[error("not (yet) a member of space {0:?}")]
    SpaceNotJoined(Topic),

    #[error("space task failed: {0}")]
    SpaceTask(#[from] tokio::task::JoinError),

    #[error("stream drain is gone")]
    DrainClosed,

    #[error("streams are shut down")]
    ShutDown,

    #[error(transparent)]
    Network(#[from] NetworkError),
}

#[derive(Clone, Debug, Error)]
pub enum ProcessorError {
    #[error("application layer processing error: {0}")]
    App(String),

    #[error("system layer processing error: {0}")]
    System(String),
}

/// Why a locally published operation did not finish processing.
#[derive(Debug, Error)]
pub enum ProcessError {
    #[error("system layer never reported the operation processed: {0}")]
    System(String),

    #[error(transparent)]
    Processor(ProcessorError),

    #[error("application processor went away before processing the operation")]
    ProcessorGone,
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use futures::future::join_all;
    use p2panda::operation::LogId;
    use p2panda::{Node, Topic};

    use crate::node::streams::{P2panda, ProcessError, ProcessorEvent, StreamsError, TopicDrain};
    use crate::testing::setup_tracing;
    use crate::{ChatMessageContent, ChatPayload, Payload};

    use super::TopicStreams;

    fn chat(message: &str) -> Payload {
        Payload::Chat(ChatPayload::Message(ChatMessageContent::text_only(message)))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn subscribe_and_send() {
        setup_tracing(&["dashchat=info"], true);

        let network_id = Topic::random();

        let topic_a = Topic::random();
        let topic_b = Topic::random();

        let alice = Node::builder()
            .network_id(network_id.into())
            .spawn()
            .await
            .unwrap();
        let bobbi = Node::builder()
            .network_id(network_id.into())
            .spawn()
            .await
            .unwrap();

        let (alice_streams, alice_drain) = TopicStreams::<Payload>::new(P2panda::new(alice), None);
        let (bobbi_streams, bobbi_drain) = TopicStreams::<Payload>::new(P2panda::new(bobbi), None);

        // Both alice and bobbi subscribe to topics a & b.
        for topic in [topic_a, topic_b] {
            assert!(alice_streams.subscribe(topic).await.unwrap());
            assert!(bobbi_streams.subscribe(topic).await.unwrap());
        }

        // Alice sends a message into each topic.
        let topic_a_message = chat("hey from topic a!");
        let topic_b_message = chat("hey from topic b!");

        let mut processed_futures = vec![];
        for (topic, payload) in [
            (topic_a, topic_a_message.clone()),
            (topic_b, topic_b_message.clone()),
        ] {
            let processed_future = alice_streams.publish(topic, payload).await.unwrap();
            processed_futures.push(processed_future);
        }

        // Both alice and bobbi receive the messages on their events stream.
        for mut drain in [alice_drain, bobbi_drain] {
            let mut topic_a_message_received = false;
            let mut topic_b_message_received = false;
            while let Some(ProcessorEvent::Operation {
                operation,
                processed_tx,
                ..
            }) = drain.next().await
            {
                if let Some(processed_tx) = processed_tx {
                    let _ = processed_tx.send(Ok(operation.processed().header().clone()));
                }

                if operation.message() == &topic_a_message {
                    topic_a_message_received = true;
                }

                if operation.message() == &topic_b_message {
                    topic_b_message_received = true;
                }

                if topic_a_message_received && topic_b_message_received {
                    break;
                }
            }
        }

        for header in join_all(processed_futures).await {
            header.unwrap();
        }
    }

    async fn spawn_node() -> Node {
        Node::builder()
            .network_id(Topic::random().into())
            .spawn()
            .await
            .unwrap()
    }

    /// Pull the drain forever, acknowledging every operation as processed.
    fn spawn_acking_drain(mut drain: TopicDrain<Payload>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            while let Some(event) = drain.next().await {
                if let ProcessorEvent::Operation {
                    operation,
                    processed_tx: Some(processed_tx),
                    ..
                } = event
                {
                    let _ = processed_tx.send(Ok(operation.processed().header().clone()));
                }
            }
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn concurrent_publishes_form_one_log() {
        setup_tracing(&["dashchat=info"], true);
        let topic = Topic::random();
        let (streams, drain) = TopicStreams::<Payload>::new(P2panda::new(spawn_node().await), None);
        let streams = Arc::new(streams);
        let drain_task = spawn_acking_drain(drain);
        streams.subscribe(topic).await.unwrap();

        let publishes = (0..10).map(|i| {
            let streams = streams.clone();
            tokio::spawn(async move {
                streams
                    .publish(topic, chat(&format!("message {i}")))
                    .await
                    .unwrap()
                    .await
                    .unwrap()
            })
        });
        let mut headers: Vec<_> = join_all(publishes)
            .await
            .into_iter()
            .map(|header| header.unwrap())
            .collect();
        headers.sort_by_key(|header| header.seq_num);

        for (seq_num, pair) in headers.windows(2).enumerate() {
            assert_eq!(pair[0].seq_num, seq_num as u32);
            assert_eq!(pair[1].backlink, Some(pair[0].hash()));
        }
        assert_eq!(headers.len(), 10);
        drain_task.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn publish_to_path_keeps_its_own_log_in_the_topic() {
        let topic = Topic::random();
        let other_log = LogId::from_topic_and_path(topic, "/other");
        let node = Node::builder().offline().spawn().await.unwrap();
        let (streams, drain) = TopicStreams::<Payload>::new(P2panda::new(node), None);
        let drain_task = spawn_acking_drain(drain);
        streams.subscribe(topic).await.unwrap();

        let mut published = Vec::new();
        for path in [None, Some("/other"), Some("/other"), None] {
            let process_fut = match path {
                Some(path) => streams.publish_to_path(topic, path, chat("hi")).await,
                None => streams.publish(topic, chat("hi")).await,
            };
            let header = process_fut.unwrap().await.unwrap();
            published.push((header.extensions.log_id(), header.seq_num));
        }

        let default_log = LogId::from_topic(topic);
        assert_eq!(
            published,
            vec![
                (default_log, 0),
                (other_log, 0),
                (other_log, 1),
                (default_log, 1)
            ]
        );
        drain_task.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn racing_subscribes_open_a_topic_once() {
        let topic = Topic::random();
        let (streams, _drain) =
            TopicStreams::<Payload>::new(P2panda::new(spawn_node().await), None);
        let streams = Arc::new(streams);

        let subscribes = (0..4).map(|_| {
            let streams = streams.clone();
            tokio::spawn(async move { streams.subscribe(topic).await.unwrap() })
        });
        let opened = join_all(subscribes)
            .await
            .into_iter()
            .filter(|opened| *opened.as_ref().unwrap())
            .count();
        assert_eq!(opened, 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn shutdown_fails_in_flight_publish_and_refuses_new_ones() {
        let topic = Topic::random();
        let (streams, drain) = TopicStreams::<Payload>::new(P2panda::new(spawn_node().await), None);
        streams.subscribe(topic).await.unwrap();

        let in_flight = streams
            .publish(topic, chat("never processed"))
            .await
            .unwrap();
        streams.shutdown().await;
        drop(drain);

        assert!(matches!(in_flight.await, Err(ProcessError::ProcessorGone)));
        assert!(matches!(
            streams.publish(topic, chat("after shutdown")).await,
            Err(StreamsError::ShutDown)
        ));
        assert!(matches!(
            streams.subscribe(topic).await,
            Err(StreamsError::ShutDown)
        ));
    }
}
