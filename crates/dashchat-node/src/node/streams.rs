use std::any::Any;
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use aliased::Aliasing;
use futures::future::{BoxFuture, Shared, join};
use futures::{FutureExt, Stream, StreamExt};
use p2panda::network::NetworkError;
use p2panda::node::{CreateSpaceError, CreateStreamError, SubscribeSpaceError};
use p2panda::operation::{Header, Operation};
use p2panda::spaces::{AccessLevel, ActorId, PendingSpace, PublishSpaceError, SpaceSubscription};
use p2panda::streams::{
    AckedError, EphemeralStreamPublisher, EphemeralStreamSubscription, ImportError,
    ProcessedOperation, PublishError, Source, StreamEvent, StreamFrom, StreamPublisher,
    StreamSubscription,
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
use tokio::sync::{RwLockReadGuard, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};
use tracing::{error, warn};

const SPACE_JOIN_TIMEOUT: Duration = Duration::from_secs(30);

type P2pandaSpace<M> = Arc<p2panda::spaces::Space<M>>;
type Joining<M> = Shared<BoxFuture<'static, Option<P2pandaSpace<M>>>>;
type Event =
    p2panda::processor::Event<p2panda::operation::LogId, p2panda::operation::Extensions, Topic>;
type OperationStream = Pin<Box<dyn Stream<Item = Operation> + Send>>;

pub(crate) type ProcessedTx = oneshot::Sender<Result<Header, ProcessorError>>;
type ProcessedRx = oneshot::Receiver<Result<Header, ProcessorError>>;

/// Senders for locally authored operations awaiting application processing, keyed by
/// operation hash. When the operation has been fully processed, we remove the sender from
/// the map and fire its signal.
type InProcess = Arc<std::sync::Mutex<HashMap<Hash, ProcessedTx>>>;

/// What the operations of one topic's stream carry. p2panda decodes every
/// operation of a stream as the body type the stream was opened with, so a
/// body that is not one never reaches us.
pub(crate) trait Body:
    Serialize + DeserializeOwned + std::fmt::Debug + Clone + Send + Sync + 'static
{
}

impl<M> Body for M where
    M: Serialize + DeserializeOwned + std::fmt::Debug + Clone + Send + Sync + 'static
{
}

/// What a processed operation says apart from its body.
#[derive(Clone, Debug)]
pub struct TopicOperation {
    topic: Topic,
    event: Event,
}

impl TopicOperation {
    pub(crate) fn of<M>(operation: &ProcessedOperation<M>) -> Self {
        Self {
            topic: operation.topic(),
            event: operation.processed().clone(),
        }
    }

    pub fn topic(&self) -> Topic {
        self.topic
    }

    pub fn id(&self) -> Hash {
        self.event.hash()
    }

    pub fn author(&self) -> p2panda::VerifyingKey {
        self.event.header().verifying_key
    }

    pub fn processed(&self) -> &Event {
        &self.event
    }
}

/// What a [`TopicStream`] of bodies `M` hands everything it receives to, from
/// the stream's own task.
///
/// `process` must never await a publish into the topic it is processing:
/// p2panda's per-topic pipeline is bounded all the way through to the
/// subscription, so such a publish can wait on the very task it is blocking
/// (see `late_joiner_syncing_crossing_replies_can_hit_target_not_found` in
/// `tests/reply_messages.rs`, which hangs this way).
pub(crate) trait Processor<M>: Send + Sync + 'static {
    /// Process an operation. `processed_tx` is set when a local publish is
    /// awaiting it, and must be resolved once processing is done.
    fn process(
        &self,
        operation: ProcessedOperation<M>,
        source: Source,
        processed_tx: Option<ProcessedTx>,
    ) -> impl Future<Output = ()> + Send;

    /// The membership of the space `topic` changed.
    fn space_members_changed(&self, topic: Topic) -> impl Future<Output = ()> + Send;

    /// A group-auth operation on `topic`'s space was processed.
    fn group_membership_op(&self, topic: Topic, header: Header);
}

/// One topic's p2panda stream, whose operations carry an `M`.
///
/// For a space, the publisher is available from the start, so operations can
/// be imported into the topic before we are admitted. The space API itself
/// waits for p2panda to report us joined, which for a subscribed space
/// happens once the admitting control messages arrive.
pub struct TopicStream<M: Body> {
    topic: Topic,
    tx: StreamPublisher<M>,
    /// Set if the topic is a space: the space, once p2panda reports us joined.
    joining: Option<Joining<M>>,
    in_process: InProcess,
}

/// A [`TopicStream`] that is open, with nothing reading its subscription yet.
pub(crate) struct Unstarted<M: Body, S> {
    stream: TopicStream<M>,
    subscription: S,
}

impl<M: Body, S> Unstarted<M, S> {
    pub(crate) fn topic(&self) -> Topic {
        self.stream.topic
    }
}

impl<M: Body> TopicStream<M> {
    fn plain(topic: Topic, tx: StreamPublisher<M>) -> Self {
        Self {
            topic,
            tx,
            joining: None,
            in_process: Default::default(),
        }
    }

    fn created(space: p2panda::spaces::Space<M>) -> Self {
        Self {
            topic: Topic::from(space.id()),
            tx: space.publisher().clone(),
            joining: Some(
                futures::future::ready(Some(Arc::new(space)))
                    .boxed()
                    .shared(),
            ),
            in_process: Default::default(),
        }
    }

    fn pending(topic: Topic, space: PendingSpace<M>) -> Self {
        Self {
            topic,
            tx: space.publisher().clone(),
            joining: Some(
                async move {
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
            ),
            in_process: Default::default(),
        }
    }

    /// The space, once p2panda reports us joined, or an error if that takes
    /// longer than [`SPACE_JOIN_TIMEOUT`].
    async fn joined_in_time(&self) -> Result<P2pandaSpace<M>, StreamsError> {
        let joining = self
            .joining
            .clone()
            .ok_or(StreamsError::NotASpace(self.topic))?;
        tokio::time::timeout(SPACE_JOIN_TIMEOUT, joining)
            .await
            .ok()
            .flatten()
            .ok_or(StreamsError::SpaceNotJoined(self.topic))
    }

    /// Publish a body into the log at `path` of the topic, as it is.
    pub(crate) async fn publish_to_path(
        &self,
        path: &str,
        body: M,
    ) -> Result<ProcessFuture, StreamsError> {
        let (processed_tx, processed_rx) = oneshot::channel();
        let mut registered = None;
        // `publish_with` calls back before the operation enters the pipeline, so the entry
        // is in place before the stream's task can see the operation.
        let published = self
            .tx
            .publish_to_path_with(path, body, |hash| {
                self.in_process.lock().unwrap().insert(hash, processed_tx);
                registered = Some(hash);
            })
            .await;

        match published {
            Ok(publish_fut) => {
                publish_fut.hash().alias_numbered();
                Ok(ProcessFuture::new(
                    publish_fut
                        .map(|published| published.map(|_| ()).map_err(|err| err.to_string())),
                    processed_rx,
                ))
            }
            Err(err) => {
                if let Some(hash) = registered {
                    self.in_process.lock().unwrap().remove(&hash);
                }
                Err(err.into())
            }
        }
    }

    /// Publish a body into the space, encrypted towards it. With a
    /// `timestamp`, the body is one its author first wrote elsewhere, at
    /// that time.
    pub(crate) async fn publish(
        &self,
        body: M,
        timestamp: Option<Timestamp>,
    ) -> Result<ProcessFuture, StreamsError> {
        let (processed_tx, processed_rx) = oneshot::channel();
        let in_process = self.in_process.clone();
        let space = self.joined_in_time().await?;
        // p2panda's state futures are deep, so this runs on its own task.
        let published = tokio::spawn(async move {
            let mut registered = None;
            let before_send = |hash| {
                in_process.lock().unwrap().insert(hash, processed_tx);
                registered = Some(hash);
            };
            let published = match timestamp {
                Some(timestamp) => space.publish_at_with(body, timestamp, before_send).await,
                None => space.publish_with(body, before_send).await,
            };
            published.map_err(|err| (err, registered))
        })
        .await?;

        match published {
            Ok(space_fut) => {
                space_fut.hash().alias_numbered();
                Ok(ProcessFuture::new(
                    space_fut.map(|published| published.map_err(|err| err.to_string())),
                    processed_rx,
                ))
            }
            Err((err, registered)) => {
                if let Some(hash) = registered {
                    self.in_process.lock().unwrap().remove(&hash);
                }
                Err(Box::new(err).into())
            }
        }
    }

    /// Fail the local publish awaiting `hash`, if any.
    fn fail(in_process: &InProcess, hash: Hash, reason: String) {
        if let Some(processed_tx) = in_process.lock().unwrap().remove(&hash) {
            let _ = processed_tx.send(Err(ProcessorError::System(reason)));
        }
    }

    /// Read `subscription` until it ends or `stop` fires, handing what it
    /// yields to `processor`.
    ///
    /// An operation whose body does not decode as `M` is not one the topic
    /// carries. p2panda never acks it, so it is acked here: unacked, it would
    /// be replayed on every start.
    async fn run(
        topic: Topic,
        mut subscription: impl Subscription<M>,
        in_process: InProcess,
        processor: impl Processor<M>,
        mut stop: watch::Receiver<bool>,
    ) {
        loop {
            let event = tokio::select! {
                biased;
                _ = stop.wait_for(|stop| *stop) => break,
                event = subscription.next() => event,
            };
            let Some(event) = event else { break };
            match event {
                StreamEvent::Processed { operation, source } => {
                    let processed_tx = in_process.lock().unwrap().remove(&operation.id());
                    processor.process(operation, source, processed_tx).await;
                }
                StreamEvent::DecodeFailed { event, error } => {
                    warn!(op = ?event.hash().aliased(), ?error, "dropping an operation its topic does not carry");
                    if let Err(err) = subscription.ack(event.hash()).await {
                        warn!(?err, "failed to ack an operation that does not decode");
                    }
                    Self::fail(
                        &in_process,
                        event.hash(),
                        format!("decoding failed: {error}"),
                    );
                }
                StreamEvent::ProcessingFailed { event, error, .. } => {
                    warn!("error processing operation: {error:?}");
                    Self::fail(
                        &in_process,
                        event.hash(),
                        format!("processing failed: {error}"),
                    );
                }
                StreamEvent::AckFailed { event, error } => {
                    warn!("error acking operation: {error:?}");
                    Self::fail(&in_process, event.hash(), format!("acking failed: {error}"));
                }
                StreamEvent::ReplayFailed { error } => {
                    warn!("error replaying stream: {error:?}");
                }
                StreamEvent::Space { .. } => processor.space_members_changed(topic).await,
                StreamEvent::Group { event, .. } => {
                    processor.group_membership_op(topic, event.header().clone());
                }
                _ => {}
            }
        }
    }
}

/// A p2panda subscription whose operations can be acked by hash.
pub(crate) trait Subscription<M>:
    Stream<Item = StreamEvent<M>> + Unpin + Send + Sync + 'static
{
    fn ack(&self, id: Hash) -> impl Future<Output = Result<(), AckedError>> + Send;
}

impl<M> Subscription<M> for StreamSubscription<M>
where
    M: std::fmt::Debug + Serialize + for<'a> Deserialize<'a> + Send + Sync + 'static,
{
    fn ack(&self, id: Hash) -> impl Future<Output = Result<(), AckedError>> + Send {
        StreamSubscription::ack(self, id)
    }
}

impl<M> Subscription<M> for SpaceSubscription<M>
where
    M: std::fmt::Debug + Serialize + for<'a> Deserialize<'a> + Send + Sync + 'static,
{
    fn ack(&self, id: Hash) -> impl Future<Output = Result<(), AckedError>> + Send {
        SpaceSubscription::ack(self, id)
    }
}

/// A space we are joined to, for what does not depend on the body its
/// operations carry.
pub trait JoinedSpace: Send + Sync {
    fn add(&self, actor: ActorId, access: AccessLevel) -> BoxFuture<'_, anyhow::Result<Vec<Hash>>>;

    fn remove(&self, actor: ActorId) -> BoxFuture<'_, anyhow::Result<Vec<Hash>>>;

    fn promote(
        &self,
        actor: ActorId,
        access: AccessLevel,
    ) -> BoxFuture<'_, anyhow::Result<Vec<Hash>>>;

    fn demote(
        &self,
        actor: ActorId,
        access: AccessLevel,
    ) -> BoxFuture<'_, anyhow::Result<Vec<Hash>>>;

    fn read_secrets<'a>(
        &'a self,
        f: Box<dyn FnOnce(&SpaceSecrets<'_>) + Send + 'a>,
    ) -> BoxFuture<'a, anyhow::Result<()>>;
}

impl<M: Body> JoinedSpace for p2panda::spaces::Space<M> {
    fn add(&self, actor: ActorId, access: AccessLevel) -> BoxFuture<'_, anyhow::Result<Vec<Hash>>> {
        async move { Ok(self.add(actor, access).await?) }.boxed()
    }

    fn remove(&self, actor: ActorId) -> BoxFuture<'_, anyhow::Result<Vec<Hash>>> {
        async move { Ok(self.remove(actor).await?) }.boxed()
    }

    fn promote(
        &self,
        actor: ActorId,
        access: AccessLevel,
    ) -> BoxFuture<'_, anyhow::Result<Vec<Hash>>> {
        async move { Ok(self.promote(actor, access).await?) }.boxed()
    }

    fn demote(
        &self,
        actor: ActorId,
        access: AccessLevel,
    ) -> BoxFuture<'_, anyhow::Result<Vec<Hash>>> {
        async move { Ok(self.demote(actor, access).await?) }.boxed()
    }

    fn read_secrets<'a>(
        &'a self,
        f: Box<dyn FnOnce(&SpaceSecrets<'_>) + Send + 'a>,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        async move { Ok(self.with_secrets(f).await?) }.boxed()
    }
}

impl dyn JoinedSpace {
    pub async fn with_secrets<T: Send>(
        &self,
        f: impl FnOnce(&SpaceSecrets<'_>) -> T + Send,
    ) -> anyhow::Result<T> {
        let mut read = None;
        self.read_secrets(Box::new(|secrets| read = Some(f(secrets))))
            .await?;
        read.ok_or_else(|| anyhow::anyhow!("the space's secrets were not read"))
    }
}

/// The stream of a space we created or subscribed to, for what does not
/// depend on the body its operations carry.
pub trait SpaceStream: Send + Sync {
    /// Wait, for as long as it takes, until p2panda reports us joined.
    fn joined(&self) -> BoxFuture<'_, Result<(), StreamsError>>;

    /// The space, or an error if we are not joined within [`SPACE_JOIN_TIMEOUT`].
    fn joined_space(&self) -> BoxFuture<'_, Result<Arc<dyn JoinedSpace>, StreamsError>>;
}

pub type Space = Arc<dyn SpaceStream>;

impl<M: Body> SpaceStream for TopicStream<M> {
    fn joined(&self) -> BoxFuture<'_, Result<(), StreamsError>> {
        async move {
            let joining = self
                .joining
                .clone()
                .ok_or(StreamsError::NotASpace(self.topic))?;
            match joining.await {
                Some(_) => Ok(()),
                None => Err(StreamsError::SpaceNotJoined(self.topic)),
            }
        }
        .boxed()
    }

    fn joined_space(&self) -> BoxFuture<'_, Result<Arc<dyn JoinedSpace>, StreamsError>> {
        async move {
            let space: Arc<dyn JoinedSpace> = self.joined_in_time().await?;
            Ok(space)
        }
        .boxed()
    }
}

impl dyn SpaceStream {
    /// Run a Space function on its own task and await it.
    ///
    /// p2panda's state futures are deep and can easily overflow the stack.
    /// Therefore, we require any state operation to be run on its own task.
    pub async fn run<T, E, F>(
        &self,
        f: impl FnOnce(Arc<dyn JoinedSpace>) -> F + Send + 'static,
    ) -> Result<Result<T, E>, StreamsError>
    where
        T: Send + 'static,
        E: Send + 'static,
        F: Future<Output = Result<T, E>> + Send + 'static,
    {
        let space = self.joined_space().await?;
        Ok(tokio::spawn(async move { f(space).await }).await?)
    }
}

/// An open [`TopicStream`] of any body type.
trait OpenStream: Any + Send + Sync {
    fn import(&self, stream: OperationStream) -> BoxFuture<'_, Result<(), ImportError>>;

    /// The stream as a space's, if its topic is one.
    fn space(self: Arc<Self>) -> Option<Space>;

    /// Fail every publish still awaiting processing.
    fn fail_in_process(&self);
}

impl<M: Body> OpenStream for TopicStream<M> {
    fn import(&self, stream: OperationStream) -> BoxFuture<'_, Result<(), ImportError>> {
        async move { self.tx.import(stream).await.map(|_| ()) }.boxed()
    }

    fn space(self: Arc<Self>) -> Option<Space> {
        match self.joining {
            Some(_) => Some(self),
            None => None,
        }
    }

    fn fail_in_process(&self) {
        self.in_process.lock().unwrap().clear();
    }
}

struct Open {
    stream: Arc<dyn OpenStream>,
    task: JoinHandle<()>,
}

impl Open {
    fn typed<M: Body>(&self, topic: Topic) -> Result<Arc<TopicStream<M>>, StreamsError> {
        let stream: Arc<dyn Any + Send + Sync> = self.stream.clone();
        stream
            .downcast()
            .map_err(|_| StreamsError::WrongBody(topic))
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

/// The open topic streams of a node, each a [`TopicStream`] of the body type
/// its topic carries, read by a task of its own.
///
/// This is a thin wrapper around the p2panda node API.
pub struct TopicStreams {
    /// p2panda node. Taken by [`shutdown`](Self::shutdown): dropping it stops p2panda's
    /// network actors, which share the operation store's pool.
    node: tokio::sync::RwLock<Option<p2panda::Node>>,

    /// Prefix for each topic stream's ack cursor name. `None` uses p2panda's
    /// default per-topic cursor (`"{topic}"`);
    stream_cursor_prefix: Option<String>,

    /// Held across opening a new topic's stream so two callers racing on the same new topic
    /// can't open it twice.
    open: tokio::sync::Mutex<HashMap<Topic, Open>>,

    /// Import tasks, spawned so an import does not block its caller.
    imports: std::sync::Mutex<JoinSet<()>>,

    /// Tells every stream's task to finish what it is processing and stop.
    stop: watch::Sender<bool>,

    shut_down: AtomicBool,
}

impl TopicStreams {
    pub(crate) fn new(node: p2panda::Node, stream_cursor_prefix: Option<String>) -> Self {
        Self {
            node: tokio::sync::RwLock::new(Some(node)),
            stream_cursor_prefix,
            open: Default::default(),
            imports: Default::default(),
            stop: watch::Sender::new(false),
            shut_down: AtomicBool::new(false),
        }
    }

    /// The cursor `topic`'s stream or space is subscribed under: `"{prefix}:{topic}"`, or the
    /// topic itself (p2panda's default) when there is no prefix.
    fn cursor_name(&self, topic: Topic) -> Option<String> {
        self.stream_cursor_prefix
            .as_ref()
            .map(|prefix| format!("{prefix}:{topic}"))
    }

    #[deprecated = "direct p2panda node access is bad encapsulation for TopicStreams (private access is fine, public access needs to be removed)"]
    pub(crate) async fn with_node<T>(
        &self,
        f: impl AsyncFnOnce(&p2panda::Node) -> T,
    ) -> Result<T, StreamsError> {
        let node = RwLockReadGuard::try_map(self.node.read().await, Option::as_ref)
            .map_err(|_| StreamsError::ShutDown)?;
        Ok(Box::pin(f(&node)).await)
    }

    fn ensure_node(&self) -> Result<(), StreamsError> {
        if self.shut_down.load(Ordering::Acquire) {
            Err(StreamsError::ShutDown)
        } else {
            Ok(())
        }
    }

    /// Open a topic stream, tracking its ack cursor under a per-topic name. With
    /// a cursor prefix set (the iOS push extension) the name is
    /// `"{prefix}:{topic}"`, so each topic keeps its own cursor while staying
    /// distinct from the app's default `"{topic}"` cursor: the two processes
    /// share one database and must not advance each other's cursors.
    async fn open_stream<M: Body>(
        &self,
        topic: Topic,
    ) -> Result<Unstarted<M, StreamSubscription<M>>, StreamsError> {
        let cursor_name = self.cursor_name(topic);
        #[allow(deprecated)]
        let (tx, subscription) = self
            .with_node(async |node| {
                node.stream_from(topic, StreamFrom::Frontier, cursor_name)
                    .await
            })
            .await??;
        Ok(Unstarted {
            stream: TopicStream::plain(topic, tx),
            subscription,
        })
    }

    /// Subscribe to the space `topic`, whose operations carry an `M`.
    async fn open_space<M: Body>(
        &self,
        topic: Topic,
    ) -> Result<Unstarted<M, SpaceSubscription<M>>, StreamsError> {
        let cursor_name = self.cursor_name(topic);
        #[allow(deprecated)]
        let (space, subscription) = self
            .with_node(async |node| {
                node.space_from::<M>(topic, StreamFrom::Frontier, cursor_name)
                    .await
            })
            .await??;
        Ok(Unstarted {
            stream: TopicStream::pending(topic, space),
            subscription,
        })
    }

    /// Create a space with only us in it, at an id p2panda generates, whose
    /// operations carry an `M`. Nothing reads it until it is [started](Self::start).
    pub(crate) async fn create_space<M: Body>(
        &self,
    ) -> Result<Unstarted<M, SpaceSubscription<M>>, StreamsError> {
        self.create_space_at(None).await
    }

    /// Create a space, at an id of our choosing if `at` is set, as someone
    /// publishing their own create for an id that is already taken would.
    pub(crate) async fn create_space_at<M: Body>(
        &self,
        at: Option<Topic>,
    ) -> Result<Unstarted<M, SpaceSubscription<M>>, StreamsError> {
        self.ensure_node()?;
        #[allow(deprecated)]
        let (space, subscription) = self
            .with_node(async |node| match at {
                #[cfg(feature = "testing")]
                Some(topic) => node.create_space_with_id::<M>(topic).await,
                #[cfg(not(feature = "testing"))]
                Some(_) => unreachable!("a space id is only chosen in tests"),
                None => node.create_space::<M>().await,
            })
            .await??;
        let stream = TopicStream::created(space);
        tracing::info!(topic = ?stream.topic.aliased(), "create_space");
        Ok(Unstarted {
            stream,
            subscription,
        })
    }

    /// Start reading an open stream on a task of its own, handing what it
    /// receives to `processor`.
    pub(crate) async fn start<M: Body>(
        &self,
        unstarted: Unstarted<M, impl Subscription<M>>,
        processor: impl Processor<M>,
    ) -> Result<Arc<TopicStream<M>>, StreamsError> {
        let mut open = self.open.lock().await;
        self.ensure_node()?;
        Ok(self.start_in(&mut open, unstarted, processor))
    }

    fn start_in<M: Body>(
        &self,
        open: &mut HashMap<Topic, Open>,
        unstarted: Unstarted<M, impl Subscription<M>>,
        processor: impl Processor<M>,
    ) -> Arc<TopicStream<M>> {
        let Unstarted {
            stream,
            subscription,
        } = unstarted;
        let topic = stream.topic;
        let stream = Arc::new(stream);
        let task = tokio::spawn(TopicStream::run(
            topic,
            subscription,
            stream.in_process.clone(),
            processor,
            self.stop.subscribe(),
        ));
        let started = Open {
            stream: stream.clone(),
            task,
        };
        if let Some(replaced) = open.insert(topic, started) {
            replaced.task.abort();
        }
        stream
    }

    /// Subscribe to the space `topic`, whose operations carry an `M`, unless
    /// we already are.
    pub(crate) async fn join_space<M: Body>(
        &self,
        topic: Topic,
        processor: impl Processor<M>,
    ) -> Result<Arc<TopicStream<M>>, StreamsError> {
        let mut open = self.open.lock().await;
        self.ensure_node()?;
        if let Some(existing) = open.get(&topic) {
            return existing.typed(topic);
        }
        let unstarted = self.open_space::<M>(topic).await?;
        Ok(self.start_in(&mut open, unstarted, processor))
    }

    /// Subscribe to the plain topic `topic`, whose operations carry an `M`.
    /// Returns `false` if already subscribed.
    #[tracing::instrument(skip(self, processor), fields(topic = ?topic.aliased()))]
    pub(crate) async fn subscribe<M: Body>(
        &self,
        topic: Topic,
        processor: impl Processor<M>,
    ) -> Result<bool, StreamsError> {
        let mut open = self.open.lock().await;
        self.ensure_node()?;
        if let Some(existing) = open.get(&topic) {
            existing.typed::<M>(topic)?;
            return Ok(false);
        }
        let unstarted = self.open_stream::<M>(topic).await?;
        self.start_in(&mut open, unstarted, processor);
        tracing::info!(topic = ?topic.aliased(), "topic subscribed");
        Ok(true)
    }

    #[allow(unused)]
    pub(crate) async fn unsubscribe(&self, topic: Topic) {
        if let Some(closed) = self.open.lock().await.remove(&topic) {
            closed.task.abort();
        }
    }

    /// The open stream of `topic`, which has to carry an `M`.
    pub(crate) async fn stream<M: Body>(
        &self,
        topic: Topic,
    ) -> Result<Arc<TopicStream<M>>, StreamsError> {
        self.ensure_node()?;
        let open = self.open.lock().await;
        open.get(&topic)
            .ok_or(StreamsError::NotSubscribed(topic))?
            .typed(topic)
    }

    /// The open stream of the space `topic`, whatever its operations carry.
    pub(crate) async fn space(&self, topic: Topic) -> Result<Space, StreamsError> {
        self.any_stream(topic)
            .await?
            .space()
            .ok_or(StreamsError::NotASpace(topic))
    }

    async fn any_stream(&self, topic: Topic) -> Result<Arc<dyn OpenStream>, StreamsError> {
        self.ensure_node()?;
        let open = self.open.lock().await;
        let stream = open.get(&topic).ok_or(StreamsError::NotSubscribed(topic))?;
        Ok(stream.stream.clone())
    }

    /// Import an external stream of operations into a subscribed topic, on a
    /// task of its own. `on_failure` runs if the import fails.
    pub(crate) async fn import<F>(
        &self,
        topic: Topic,
        stream: OperationStream,
        on_failure: impl FnOnce(ImportError) -> F + Send + 'static,
    ) -> Result<(), StreamsError>
    where
        F: Future<Output = ()> + Send,
    {
        let target = self.any_stream(topic).await?;
        let mut imports = self.imports.lock().unwrap();
        while imports.try_join_next().is_some() {}
        imports.spawn(async move {
            if let Err(err) = target.import(stream).await {
                error!(topic = ?topic.aliased(), ?err, "import stream failed; topic will not receive further mailbox deliveries until unsubscribed");
                on_failure(err).await;
            }
        });
        Ok(())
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
    pub(crate) async fn ephemeral_stream<M>(
        &self,
        topic: Topic,
    ) -> Result<(EphemeralStreamPublisher<M>, EphemeralStreamSubscription<M>), StreamsError>
    where
        M: Serialize + for<'a> Deserialize<'a>,
    {
        #[allow(deprecated)]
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

    /// Refuse to open any more streams, fail every publish still awaiting
    /// processing, drop the p2panda node, and wait for every stream's task
    /// to finish the operation it is processing. Still-parked imports are
    /// aborted.
    pub(crate) async fn shutdown(&self) {
        let closed: Vec<Open> = {
            let mut open = self.open.lock().await;
            self.shut_down.store(true, Ordering::Release);
            open.drain().map(|(_, open)| open).collect()
        };
        for open in &closed {
            open.stream.fail_in_process();
        }
        self.node.write().await.take();
        let mut imports = std::mem::take(&mut *self.imports.lock().unwrap());
        imports.shutdown().await;
        self.stop.send_replace(true);
        for open in closed {
            if let Err(err) = open.task.await
                && err.is_panic()
            {
                error!(?err, "a topic stream's task panicked");
            }
        }
    }
}

/// Future which can be awaited to find out when a locally published operation has finished
/// system and application layer processing.
pub struct ProcessFuture {
    inner: Pin<Box<dyn Future<Output = Result<Header, ProcessError>> + Send>>,
}

impl ProcessFuture {
    pub fn new(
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
            inner: Box::pin(inner),
        }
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

    #[error("the body is not of the kind the topic's stream carries")]
    WrongBody(Topic),

    #[error("topic must be subscribed to first")]
    NotSubscribed(p2panda::Topic),

    #[error("not (yet) a member of space {0:?}")]
    SpaceNotJoined(Topic),

    #[error("space task failed: {0}")]
    SpaceTask(#[from] tokio::task::JoinError),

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
    use std::time::Duration;

    use futures::future::join_all;
    use p2panda::operation::{Header, LogId};
    use p2panda::streams::{ProcessedOperation, Source};
    use p2panda::{Node, Topic};
    use tokio::sync::mpsc;

    use crate::node::streams::{ProcessError, StreamsError};
    use crate::sealed::SealContext;
    use crate::testing::setup_tracing;
    use crate::{ChatAction, ChatMessageContent, DeviceId, Sealed};

    use super::{ProcessedTx, Processor, TopicStreams};

    type SealedMessage = Sealed<ChatAction>;

    /// What a plain topic's stream can carry: a sealed value.
    fn sealed(message: &str) -> SealedMessage {
        let key = p2panda::SigningKey::generate();
        let me = DeviceId::from(key.verifying_key());
        let context = SealContext {
            topic: Topic::random(),
            sender: me,
            recipient: me,
        };
        let action = ChatAction::Message(ChatMessageContent::text_only(message));
        Sealed::seal(&action, &key, &context).unwrap()
    }

    /// Reports every operation as processed, and passes its body on.
    #[derive(Clone)]
    struct Received(mpsc::UnboundedSender<SealedMessage>);

    fn received() -> (Received, mpsc::UnboundedReceiver<SealedMessage>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Received(tx), rx)
    }

    impl Processor<SealedMessage> for Received {
        async fn process(
            &self,
            operation: ProcessedOperation<SealedMessage>,
            _source: Source,
            processed_tx: Option<ProcessedTx>,
        ) {
            if let Some(processed_tx) = processed_tx {
                let _ = processed_tx.send(Ok(operation.processed().header().clone()));
            }
            let _ = self.0.send(operation.message().clone());
        }

        async fn space_members_changed(&self, _topic: Topic) {}

        fn group_membership_op(&self, _topic: Topic, _header: Header) {}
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

        let alice_streams = TopicStreams::new(alice, None);
        let bobbi_streams = TopicStreams::new(bobbi, None);
        let (alice_received, alice_rx) = received();
        let (bobbi_received, bobbi_rx) = received();

        // Both alice and bobbi subscribe to topics a & b.
        for topic in [topic_a, topic_b] {
            let subscribed = alice_streams.subscribe(topic, alice_received.clone());
            assert!(subscribed.await.unwrap());
            let subscribed = bobbi_streams.subscribe(topic, bobbi_received.clone());
            assert!(subscribed.await.unwrap());
        }

        // Alice sends a message into each topic.
        let topic_a_message = sealed("hey from topic a!");
        let topic_b_message = sealed("hey from topic b!");

        let mut processed_futures = vec![];
        for (topic, payload) in [
            (topic_a, topic_a_message.clone()),
            (topic_b, topic_b_message.clone()),
        ] {
            let stream = alice_streams.stream(topic).await.unwrap();
            let processed_future = stream.publish_to_path("", payload).await.unwrap();
            processed_futures.push(processed_future);
        }

        // Both alice and bobbi receive the messages from their streams.
        for mut rx in [alice_rx, bobbi_rx] {
            let mut topic_a_message_received = false;
            let mut topic_b_message_received = false;
            while let Some(body) = rx.recv().await {
                if body == topic_a_message {
                    topic_a_message_received = true;
                }

                if body == topic_b_message {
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

    /// A peer's stream can write a body ours does not carry. p2panda fails
    /// to decode it and goes on, and what follows it still reaches us.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_body_the_topic_does_not_carry_is_dropped() {
        let network_id = Topic::random();
        let topic = Topic::random();
        let node = || async {
            Node::builder()
                .network_id(network_id.into())
                .spawn()
                .await
                .unwrap()
        };

        let mallory = node().await;
        let (mallory_tx, _mallory_rx) = mallory
            .stream_from::<String>(topic, p2panda::streams::StreamFrom::Frontier, None)
            .await
            .unwrap();
        let alice = TopicStreams::new(node().await, None);
        let bobbi = TopicStreams::new(node().await, None);
        let (alice_received, _alice_rx) = received();
        let (bobbi_received, mut bobbi_rx) = received();
        alice.subscribe(topic, alice_received).await.unwrap();
        bobbi.subscribe(topic, bobbi_received).await.unwrap();

        let _ = mallory_tx.publish("not sealed".to_string()).await.unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let message = sealed("hi");
        let stream = alice.stream(topic).await.unwrap();
        let _published = stream.publish_to_path("", message.clone()).await.unwrap();

        let received = tokio::time::timeout(Duration::from_secs(30), bobbi_rx.recv())
            .await
            .unwrap();
        assert_eq!(received, Some(message));
    }

    /// A topic's stream carries one body type, and is not handed out as
    /// the stream of another.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stream_is_only_handed_out_as_the_type_it_was_opened_with() {
        let topic = Topic::random();
        let streams = TopicStreams::new(spawn_node().await, None);
        streams.subscribe(topic, received().0).await.unwrap();

        assert!(streams.stream::<SealedMessage>(topic).await.is_ok());
        assert!(matches!(
            streams.stream::<String>(topic).await,
            Err(StreamsError::WrongBody(_))
        ));
        assert!(matches!(
            streams.space(topic).await,
            Err(StreamsError::NotASpace(_))
        ));
    }

    async fn spawn_node() -> Node {
        Node::builder()
            .network_id(Topic::random().into())
            .spawn()
            .await
            .unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn concurrent_publishes_form_one_log() {
        setup_tracing(&["dashchat=info"], true);
        let topic = Topic::random();
        let streams = TopicStreams::new(spawn_node().await, None);
        streams.subscribe(topic, received().0).await.unwrap();
        let stream = streams.stream::<SealedMessage>(topic).await.unwrap();

        let publishes = (0..10).map(|i| {
            let stream = stream.clone();
            tokio::spawn(async move {
                stream
                    .publish_to_path("", sealed(&format!("message {i}")))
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
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn publish_to_path_keeps_its_own_log_in_the_topic() {
        let topic = Topic::random();
        let other_log = LogId::from_topic_and_path(topic, "/other");
        let node = Node::builder().offline().spawn().await.unwrap();
        let streams = TopicStreams::new(node, None);
        streams.subscribe(topic, received().0).await.unwrap();
        let stream = streams.stream::<SealedMessage>(topic).await.unwrap();

        let mut published = Vec::new();
        for path in ["", "/other", "/other", ""] {
            let process_fut = stream.publish_to_path(path, sealed("hi")).await;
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
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn racing_subscribes_open_a_topic_once() {
        let topic = Topic::random();
        let streams = Arc::new(TopicStreams::new(spawn_node().await, None));

        let subscribes = (0..4).map(|_| {
            let streams = streams.clone();
            tokio::spawn(async move { streams.subscribe(topic, received().0).await.unwrap() })
        });
        let opened = join_all(subscribes)
            .await
            .into_iter()
            .filter(|opened| *opened.as_ref().unwrap())
            .count();
        assert_eq!(opened, 1);
    }

    /// Holds on to every operation without reporting it as processed.
    #[derive(Default)]
    struct Stalled(std::sync::Mutex<Vec<ProcessedTx>>);

    impl Processor<SealedMessage> for Stalled {
        async fn process(
            &self,
            _operation: ProcessedOperation<SealedMessage>,
            _source: Source,
            processed_tx: Option<ProcessedTx>,
        ) {
            self.0.lock().unwrap().extend(processed_tx);
        }

        async fn space_members_changed(&self, _topic: Topic) {}

        fn group_membership_op(&self, _topic: Topic, _header: Header) {}
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn shutdown_fails_in_flight_publish_and_refuses_new_ones() {
        let topic = Topic::random();
        let streams = TopicStreams::new(spawn_node().await, None);
        streams.subscribe(topic, Stalled::default()).await.unwrap();
        let stream = streams.stream::<SealedMessage>(topic).await.unwrap();

        let in_flight = stream
            .publish_to_path("", sealed("never processed"))
            .await
            .unwrap();
        streams.shutdown().await;

        assert!(matches!(in_flight.await, Err(ProcessError::ProcessorGone)));
        assert!(matches!(
            streams.stream::<SealedMessage>(topic).await,
            Err(StreamsError::ShutDown)
        ));
        assert!(matches!(
            streams.subscribe(topic, received().0).await,
            Err(StreamsError::ShutDown)
        ));
    }
}
