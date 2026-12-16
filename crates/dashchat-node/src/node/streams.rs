use std::collections::HashMap;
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
use tokio::select;
use tokio::sync::{RwLockReadGuard, mpsc, oneshot};
use tokio::task::JoinSet;
use tokio_stream::StreamMap;
use tracing::{error, warn};

use crate::stores::SpaceType;
use crate::topics::TopicBody;
use crate::{
    ContactRequestAccept, DeviceGroupAction, DirectChatAction, GroupChatAction, Sealed,
    SealedEnvelope,
};

const SPACE_JOIN_TIMEOUT: Duration = Duration::from_secs(30);

type P2pandaSpace<M> = Arc<p2panda::spaces::Space<M>>;
type Event =
    p2panda::processor::Event<p2panda::operation::LogId, p2panda::operation::Extensions, Topic>;

/// The body type of one kind of space. p2panda decodes every operation of a
/// space's stream as this type, so a body that is not one never reaches us.
trait SpaceBody:
    Serialize + for<'a> Deserialize<'a> + std::fmt::Debug + Clone + Send + Sync + 'static
{
    fn operation(operation: ProcessedOperation<Self>) -> TopicOperation;
    fn joined(space: P2pandaSpace<Self>) -> JoinedSpace;
    fn typed(space: SpaceOf<Self>) -> TypedSpace;
}

macro_rules! space_body {
    ($body:ty, $variant:ident) => {
        impl SpaceBody for $body {
            fn operation(operation: ProcessedOperation<Self>) -> TopicOperation {
                TopicOperation::$variant(operation)
            }

            fn joined(space: P2pandaSpace<Self>) -> JoinedSpace {
                JoinedSpace::$variant(space)
            }

            fn typed(space: SpaceOf<Self>) -> TypedSpace {
                TypedSpace::$variant(space)
            }
        }
    };
}

space_body!(DirectChatAction, DirectChat);
space_body!(GroupChatAction, GroupChat);
space_body!(DeviceGroupAction, DeviceGroup);

/// A processed operation, with its body decoded as what its topic's stream
/// carries.
#[derive(Clone, Debug)]
pub enum TopicOperation {
    CodeInbox(ProcessedOperation<SealedEnvelope>),
    ReplyInbox(ProcessedOperation<Sealed<ContactRequestAccept>>),
    DirectChat(ProcessedOperation<DirectChatAction>),
    GroupChat(ProcessedOperation<GroupChatAction>),
    DeviceGroup(ProcessedOperation<DeviceGroupAction>),
}

macro_rules! each_operation {
    ($operation:expr, $op:ident => $body:expr) => {
        match $operation {
            TopicOperation::CodeInbox($op) => $body,
            TopicOperation::ReplyInbox($op) => $body,
            TopicOperation::DirectChat($op) => $body,
            TopicOperation::GroupChat($op) => $body,
            TopicOperation::DeviceGroup($op) => $body,
        }
    };
}

impl TopicOperation {
    pub fn topic(&self) -> Topic {
        each_operation!(self, op => op.topic())
    }

    pub fn id(&self) -> Hash {
        each_operation!(self, op => op.id())
    }

    pub fn author(&self) -> p2panda::VerifyingKey {
        each_operation!(self, op => op.author())
    }

    pub fn processed(&self) -> &Event {
        each_operation!(self, op => op.processed())
    }

    pub async fn ack(&self) -> Result<(), p2panda::streams::AckedError> {
        each_operation!(self, op => op.ack().await)
    }
}

/// A space of one body type: its publisher and, once p2panda reports us
/// joined, the space itself.
#[derive(Clone)]
struct SpaceOf<M: Serialize> {
    tx: StreamPublisher<M>,
    joined: Shared<BoxFuture<'static, Option<P2pandaSpace<M>>>>,
}

#[derive(Clone)]
enum TypedSpace {
    DirectChat(SpaceOf<DirectChatAction>),
    GroupChat(SpaceOf<GroupChatAction>),
    DeviceGroup(SpaceOf<DeviceGroupAction>),
}

macro_rules! each_space {
    ($space:expr, $s:ident => $body:expr) => {
        match $space {
            TypedSpace::DirectChat($s) => $body,
            TypedSpace::GroupChat($s) => $body,
            TypedSpace::DeviceGroup($s) => $body,
        }
    };
}

/// A space we are joined to, for what does not depend on the body its
/// operations carry.
pub enum JoinedSpace {
    DirectChat(P2pandaSpace<DirectChatAction>),
    GroupChat(P2pandaSpace<GroupChatAction>),
    DeviceGroup(P2pandaSpace<DeviceGroupAction>),
}

macro_rules! each_joined {
    ($space:expr, $s:ident => $body:expr) => {
        match $space {
            JoinedSpace::DirectChat($s) => $body,
            JoinedSpace::GroupChat($s) => $body,
            JoinedSpace::DeviceGroup($s) => $body,
        }
    };
}

impl JoinedSpace {
    pub async fn add(
        &self,
        actor: impl Into<p2panda::spaces::ActorId>,
        access: p2panda::spaces::AccessLevel,
    ) -> anyhow::Result<Vec<Hash>> {
        each_joined!(self, space => Ok(space.add(actor, access).await?))
    }

    pub async fn remove(
        &self,
        actor: impl Into<p2panda::spaces::ActorId>,
    ) -> anyhow::Result<Vec<Hash>> {
        each_joined!(self, space => Ok(space.remove(actor).await?))
    }

    pub async fn promote(
        &self,
        actor: impl Into<p2panda::spaces::ActorId>,
        access: p2panda::spaces::AccessLevel,
    ) -> anyhow::Result<Vec<Hash>> {
        each_joined!(self, space => Ok(space.promote(actor, access).await?))
    }

    pub async fn demote(
        &self,
        actor: impl Into<p2panda::spaces::ActorId>,
        access: p2panda::spaces::AccessLevel,
    ) -> anyhow::Result<Vec<Hash>> {
        each_joined!(self, space => Ok(space.demote(actor, access).await?))
    }

    pub async fn with_secrets<T>(
        &self,
        f: impl FnOnce(&SpaceSecrets<'_>) -> T,
    ) -> anyhow::Result<T> {
        each_joined!(self, space => Ok(space.with_secrets(f).await?))
    }
}

impl<M: SpaceBody> SpaceOf<M> {
    fn created(space: p2panda::spaces::Space<M>) -> Self {
        Self {
            tx: space.publisher().clone(),
            joined: futures::future::ready(Some(Arc::new(space)))
                .boxed()
                .shared(),
        }
    }

    fn pending(topic: Topic, space: PendingSpace<M>) -> Self {
        Self {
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

    /// The space, once p2panda reports us joined, or `None` if that takes
    /// longer than [`SPACE_JOIN_TIMEOUT`].
    async fn joined_in_time(&self) -> Option<P2pandaSpace<M>> {
        tokio::time::timeout(SPACE_JOIN_TIMEOUT, self.joined.clone())
            .await
            .ok()
            .flatten()
    }
}

/// A space we created or subscribed to.
///
/// The topic publisher is available from the start, so operations can be imported into the
/// topic before we are admitted. The space API itself (`run`) waits for p2panda to report us
/// joined, which for a subscribed space happens once the admitting control messages arrive.
#[derive(Clone)]
pub struct Space {
    topic: Topic,
    typed: TypedSpace,
}

impl Space {
    /// Wait, for as long as it takes, until p2panda reports us joined.
    pub async fn joined(&self) -> Result<(), StreamsError> {
        let joined = each_space!(&self.typed, space => space.joined.clone().await.is_some());
        if joined {
            Ok(())
        } else {
            Err(StreamsError::SpaceNotJoined(self.topic))
        }
    }

    /// Run a Space function on its own task and await it.
    ///
    /// p2panda's state futures are deep and can easily overflow the stack.
    /// Therefore, we require any state operation to be run on its own task.
    pub async fn run<T, E, F>(
        &self,
        f: impl FnOnce(Arc<JoinedSpace>) -> F + Send + 'static,
    ) -> Result<Result<T, E>, StreamsError>
    where
        T: Send + 'static,
        E: Send + 'static,
        F: Future<Output = Result<T, E>> + Send + 'static,
    {
        let space = each_space!(&self.typed, space => {
            space.joined_in_time().await.map(SpaceBody::joined)
        })
        .ok_or(StreamsError::SpaceNotJoined(self.topic))?;
        let space = Arc::new(space);
        Ok(tokio::spawn(async move { f(space).await }).await?)
    }

    async fn import(
        &self,
        stream: Pin<Box<dyn Stream<Item = Operation> + Send>>,
    ) -> Result<(), ImportError> {
        each_space!(&self.typed, space => space.tx.import(stream).await.map(|_| ()))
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
pub enum ProcessorEvent {
    /// An operation ready for application processing. `processed_tx` is set when a local
    /// `publish` is awaiting it, and must be resolved once processing is done.
    Operation {
        operation: TopicOperation,
        source: Source,
        processed_tx: Option<ProcessedTx>,
    },

    ImportFailed {
        topic: Topic,
        error: ImportError,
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

/// Per-topic p2panda streams.
///
/// This is a thin wrapper around the p2panda node API which holds all publish handles.
/// Every subscription stream is merged into the [`Drain`], which is created at the same
/// time as `Streams`.
pub struct TopicStreams {
    /// p2panda node. Taken by [`shutdown`](Self::shutdown): dropping it stops p2panda's
    /// network actors, which share the operation store's pool.
    node: tokio::sync::RwLock<Option<p2panda::Node>>,

    /// Prefix for each topic stream's ack cursor name. `None` uses p2panda's
    /// default per-topic cursor (`"{topic}"`);
    stream_cursor_prefix: Option<String>,

    /// All publishing channel senders.
    ///
    /// Held across opening a new topic's stream so two callers racing on the same new topic
    /// can't open it twice.
    publishers: tokio::sync::Mutex<HashMap<Topic, Publisher>>,

    /// Senders for locally authored operations awaiting application processing, keyed by
    /// operation hash. When the operation has been fully processed, we remove the sender from
    /// the map and fire its signal.
    in_process: Arc<std::sync::Mutex<HashMap<Hash, ProcessedTx>>>,

    drain_tx: mpsc::UnboundedSender<DrainCommand>,

    shut_down: AtomicBool,
}

#[derive(Clone, From)]
pub enum Publisher {
    CodeInbox(StreamPublisher<SealedEnvelope>),
    ReplyInbox(StreamPublisher<Sealed<ContactRequestAccept>>),
    Space(Space),
}

impl Publisher {
    async fn import(
        &self,
        stream: Pin<Box<dyn Stream<Item = Operation> + Send>>,
    ) -> Result<(), ImportError> {
        match self {
            Publisher::CodeInbox(tx) => tx.import(stream).await.map(|_| ()),
            Publisher::ReplyInbox(tx) => tx.import(stream).await.map(|_| ()),
            Publisher::Space(space) => space.import(stream).await,
        }
    }
}

/// What a topic's subscription hands to the [`TopicDrain`].
enum TopicEvent {
    Operation {
        operation: TopicOperation,
        source: Source,
    },
    /// A local publish of the operation `hash` must be told it failed.
    Failed {
        hash: Hash,
        reason: String,
    },
    SpaceMembersChanged {
        topic: Topic,
    },
    GroupMembershipOp {
        header: Header,
    },
}

type Subscriber = Pin<Box<dyn Stream<Item = TopicEvent> + Send>>;

/// A p2panda subscription whose operations can be acked by hash.
trait Subscription<M>: Stream<Item = StreamEvent<M>> + Unpin + Send + Sync + 'static {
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

/// The events of a p2panda subscription of bodies `M`, with each processed
/// operation wrapped by `operation`.
///
/// An operation whose body does not decode as `M` is not one its topic
/// carries. p2panda never acks it, so it is acked here: unacked, it would be
/// replayed on every start.
fn topic_events<M: Send + 'static>(
    subscription: impl Subscription<M>,
    operation: fn(ProcessedOperation<M>) -> TopicOperation,
) -> Subscriber {
    futures::stream::unfold(subscription, move |mut subscription| async move {
        loop {
            let event = subscription.next().await?;
            if let StreamEvent::DecodeFailed { event, error } = &event {
                warn!(op = ?event.hash().aliased(), ?error, "dropping an operation its topic does not carry");
                if let Err(err) = subscription.ack(event.hash()).await {
                    warn!(?err, "failed to ack an operation that does not decode");
                }
            }
            if let Some(event) = topic_event(event, operation) {
                return Some((event, subscription));
            }
        }
    })
    .boxed()
}

fn topic_event<M>(
    event: StreamEvent<M>,
    wrap: fn(ProcessedOperation<M>) -> TopicOperation,
) -> Option<TopicEvent> {
    let failed = |event: &Event, reason: String| TopicEvent::Failed {
        hash: event.hash(),
        reason,
    };
    match event {
        StreamEvent::Processed { operation, source } => Some(TopicEvent::Operation {
            operation: wrap(operation),
            source,
        }),
        StreamEvent::ProcessingFailed { event, error, .. } => {
            warn!("error processing operation: {error:?}");
            Some(failed(&event, format!("processing failed: {error}")))
        }
        StreamEvent::DecodeFailed { event, error } => {
            Some(failed(&event, format!("decoding failed: {error}")))
        }
        StreamEvent::ReplayFailed { error } => {
            warn!("error replaying stream: {error:?}");
            None
        }
        StreamEvent::AckFailed { event, error } => {
            warn!("error acking operation: {error:?}");
            Some(failed(&event, format!("acking failed: {error}")))
        }
        StreamEvent::Space { space_id, .. } => Some(TopicEvent::SpaceMembersChanged {
            topic: Topic::from(space_id),
        }),
        StreamEvent::Group { event, .. } => Some(TopicEvent::GroupMembershipOp {
            header: event.header().clone(),
        }),
        _ => None,
    }
}

#[derive(Clone)]
enum StreamIntent {
    JoinSpace(SpaceType),
    SubscribeCodeInbox,
    SubscribeReplyInbox,
    ExistingOnly,
}

enum DrainCommand {
    Subscribe(Topic, Subscriber),
    Unsubscribe(Topic),
    Import {
        topic: Topic,
        publisher: Publisher,
        stream: Pin<Box<dyn Stream<Item = Operation> + Send>>,
    },
}

impl TopicStreams {
    pub(crate) fn new(
        node: p2panda::Node,
        stream_cursor_prefix: Option<String>,
    ) -> (Self, TopicDrain) {
        let (drain_tx, command_rx) = mpsc::unbounded_channel();
        let processed = Arc::new(std::sync::Mutex::new(HashMap::new()));

        let drain = TopicDrain {
            streams: Default::default(),
            processed: processed.clone(),
            command_rx,
            import_tasks: JoinSet::new(),
        };

        let streams = Self {
            node: tokio::sync::RwLock::new(Some(node)),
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
    async fn open_stream<M>(
        &self,
        topic: Topic,
    ) -> Result<(StreamPublisher<M>, StreamSubscription<M>), StreamsError>
    where
        M: Serialize + DeserializeOwned + Send + 'static,
    {
        let cursor_name = self.cursor_name(topic);
        Ok(self
            .with_node(async |node| {
                node.stream_from(topic, StreamFrom::Frontier, cursor_name)
                    .await
            })
            .await??)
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

    /// The topic's publisher, creating the stream/space if this is the first use of the topic.
    ///
    /// Returns whether the stream was newly created.
    async fn publisher(
        &self,
        topic: Topic,
        space: StreamIntent,
    ) -> Result<(Publisher, bool), StreamsError> {
        self.ensure_node()?;
        let mut pubs = self.publishers.lock().await;
        if let Some(sub) = pubs.get(&topic) {
            return Ok((sub.clone(), false));
        }

        let (publisher, subscriber) = match space {
            StreamIntent::JoinSpace(space_type) => {
                let (space, subscriber) = match space_type {
                    SpaceType::DirectChat => self.open_space::<DirectChatAction>(topic).await?,
                    SpaceType::GroupChat => self.open_space::<GroupChatAction>(topic).await?,
                    SpaceType::DeviceGroup => self.open_space::<DeviceGroupAction>(topic).await?,
                };
                (Publisher::Space(space), subscriber)
            }
            StreamIntent::SubscribeCodeInbox => {
                let (tx, rx) = self.open_stream(topic).await?;
                (
                    Publisher::CodeInbox(tx),
                    topic_events(rx, TopicOperation::CodeInbox),
                )
            }
            StreamIntent::SubscribeReplyInbox => {
                let (tx, rx) = self.open_stream(topic).await?;
                (
                    Publisher::ReplyInbox(tx),
                    topic_events(rx, TopicOperation::ReplyInbox),
                )
            }
            StreamIntent::ExistingOnly => return Err(StreamsError::NotSubscribed(topic)),
        };

        pubs.insert(topic, publisher.clone());
        self.send_to_drain(DrainCommand::Subscribe(topic, subscriber))?;
        Ok((publisher, true))
    }

    /// Subscribe to the space `topic`, whose operations carry an `M`.
    async fn open_space<M: SpaceBody>(
        &self,
        topic: Topic,
    ) -> Result<(Space, Subscriber), StreamsError> {
        let cursor_name = self.cursor_name(topic);
        let (space, subscriber) = self
            .with_node(async |node| {
                node.space_from::<M>(topic, StreamFrom::Frontier, cursor_name)
                    .await
            })
            .await??;
        let typed = M::typed(SpaceOf::pending(topic, space));
        Ok((
            Space { topic, typed },
            topic_events(subscriber, M::operation),
        ))
    }

    fn send_to_drain(&self, command: DrainCommand) -> Result<(), StreamsError> {
        self.drain_tx
            .send(command)
            .map_err(|_| StreamsError::DrainClosed)
    }

    /// Create a space with only us in it, at an id p2panda generates. Its
    /// operations carry what a space of `space_type` carries.
    pub(crate) async fn create_space(
        &self,
        space_type: SpaceType,
    ) -> Result<(Topic, Space), StreamsError> {
        match space_type {
            SpaceType::DirectChat => self.create_space_of::<DirectChatAction>(None).await,
            SpaceType::GroupChat => self.create_space_of::<GroupChatAction>(None).await,
            SpaceType::DeviceGroup => self.create_space_of::<DeviceGroupAction>(None).await,
        }
    }

    /// Create a space at an id of our choosing, as someone publishing their own
    /// create for an id that is already taken would.
    #[cfg(feature = "testing")]
    pub(crate) async fn create_space_at(
        &self,
        topic: Topic,
        space_type: SpaceType,
    ) -> Result<(Topic, Space), StreamsError> {
        let at = Some(topic);
        match space_type {
            SpaceType::DirectChat => self.create_space_of::<DirectChatAction>(at).await,
            SpaceType::GroupChat => self.create_space_of::<GroupChatAction>(at).await,
            SpaceType::DeviceGroup => self.create_space_of::<DeviceGroupAction>(at).await,
        }
    }

    async fn create_space_of<M: SpaceBody>(
        &self,
        at: Option<Topic>,
    ) -> Result<(Topic, Space), StreamsError> {
        let mut pubs = self.publishers.lock().await;
        if self.shut_down.load(Ordering::Acquire) {
            return Err(StreamsError::ShutDown);
        }
        let (space, subscriber) = self
            .with_node(async |node| match at {
                #[cfg(feature = "testing")]
                Some(topic) => node.create_space_with_id::<M>(topic).await,
                #[cfg(not(feature = "testing"))]
                Some(_) => unreachable!("a space id is only chosen in tests"),
                None => node.create_space::<M>().await,
            })
            .await??;
        let topic = Topic::from(space.id());
        tracing::info!(topic = ?topic.aliased(), "create_space");
        let space = Space {
            topic,
            typed: M::typed(SpaceOf::created(space)),
        };
        pubs.insert(topic, Publisher::Space(space.clone()));
        self.send_to_drain(DrainCommand::Subscribe(
            topic,
            topic_events(subscriber, M::operation),
        ))?;
        Ok((topic, space))
    }

    /// Subscribe to the space `topic`, whose operations carry what a space
    /// of `space_type` carries.
    pub(crate) async fn join_space(
        &self,
        topic: Topic,
        space_type: SpaceType,
    ) -> Result<Space, StreamsError> {
        let (publisher, _) = self
            .publisher(topic, StreamIntent::JoinSpace(space_type))
            .await?;
        match publisher {
            Publisher::Space(space) => Ok(space),
            _ => Err(StreamsError::NotASpace(topic)),
        }
    }

    /// Subscribe to a code inbox. Returns `false` if already subscribed.
    #[tracing::instrument(skip(self), fields(topic = ?topic.aliased()))]
    pub(crate) async fn subscribe_code_inbox(&self, topic: Topic) -> Result<bool, StreamsError> {
        let intent = StreamIntent::SubscribeCodeInbox;
        let (_, opened) = self.publisher(topic, intent).await?;
        tracing::info!(topic = ?topic.aliased(), ?opened, "code inbox subscribed");
        Ok(opened)
    }

    /// Subscribe to a reply inbox. Returns `false` if already subscribed.
    #[tracing::instrument(skip(self), fields(topic = ?topic.aliased()))]
    pub(crate) async fn subscribe_reply_inbox(&self, topic: Topic) -> Result<bool, StreamsError> {
        let intent = StreamIntent::SubscribeReplyInbox;
        let (_, opened) = self.publisher(topic, intent).await?;
        tracing::info!(topic = ?topic.aliased(), ?opened, "reply inbox subscribed");
        Ok(opened)
    }

    #[allow(unused)]
    pub(crate) async fn unsubscribe(&self, topic: Topic) {
        self.publishers.lock().await.remove(&topic);
        let _ = self.send_to_drain(DrainCommand::Unsubscribe(topic));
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

    pub(crate) async fn space(&self, topic: Topic) -> Result<Space, StreamsError> {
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

    /// Publish a body into a subscribed space, encrypted towards it. The body has to be
    /// of the kind the space's stream carries.
    pub(crate) async fn publish(
        &self,
        topic: Topic,
        body: TopicBody,
    ) -> Result<ProcessFuture, StreamsError> {
        let space = self.space(topic).await?;
        let process_fut = self.publish_encrypted(&space, body, None).await?;
        process_fut.hash().alias_numbered();
        Ok(process_fut)
    }

    /// Publish into a space a body its author first wrote elsewhere, dated `timestamp`.
    pub(crate) async fn republish(
        &self,
        topic: Topic,
        body: TopicBody,
        timestamp: Timestamp,
    ) -> Result<ProcessFuture, StreamsError> {
        let space = self.space(topic).await?;
        let process_fut = self
            .publish_encrypted(&space, body, Some(timestamp))
            .await?;
        process_fut.hash().alias_numbered();
        Ok(process_fut)
    }

    /// Publish a sealed value into the log at `path` of a subscribed code inbox.
    pub(crate) async fn publish_code_inbox(
        &self,
        topic: Topic,
        path: &str,
        body: SealedEnvelope,
    ) -> Result<ProcessFuture, StreamsError> {
        let (publisher, _) = self.publisher(topic, StreamIntent::ExistingOnly).await?;
        let Publisher::CodeInbox(tx) = publisher else {
            return Err(StreamsError::WrongBody(topic));
        };
        let process_fut = self.publish_plain(&tx, path, body).await?;
        process_fut.hash().alias_numbered();
        Ok(process_fut)
    }

    /// Publish a sealed acceptance into the log at `path` of a subscribed reply inbox.
    pub(crate) async fn publish_reply_inbox(
        &self,
        topic: Topic,
        path: &str,
        body: Sealed<ContactRequestAccept>,
    ) -> Result<ProcessFuture, StreamsError> {
        let (publisher, _) = self.publisher(topic, StreamIntent::ExistingOnly).await?;
        let Publisher::ReplyInbox(tx) = publisher else {
            return Err(StreamsError::WrongBody(topic));
        };
        let process_fut = self.publish_plain(&tx, path, body).await?;
        process_fut.hash().alias_numbered();
        Ok(process_fut)
    }

    async fn publish_plain<M: Serialize>(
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
        space: &Space,
        body: TopicBody,
        timestamp: Option<Timestamp>,
    ) -> Result<ProcessFuture, StreamsError> {
        match (&space.typed, body) {
            (TypedSpace::DirectChat(typed), TopicBody::DirectChat(body)) => {
                self.publish_into(space.topic, typed, body, timestamp).await
            }
            (TypedSpace::GroupChat(typed), TopicBody::GroupChat(body)) => {
                self.publish_into(space.topic, typed, body, timestamp).await
            }
            (TypedSpace::DeviceGroup(typed), TopicBody::DeviceGroup(body)) => {
                self.publish_into(space.topic, typed, body, timestamp).await
            }
            _ => Err(StreamsError::WrongBody(space.topic)),
        }
    }

    async fn publish_into<M: SpaceBody>(
        &self,
        topic: Topic,
        space: &SpaceOf<M>,
        payload: M,
        timestamp: Option<Timestamp>,
    ) -> Result<ProcessFuture, StreamsError> {
        let (processed_tx, processed_rx) = oneshot::channel();
        let in_process = self.in_process.clone();
        let space = space
            .joined_in_time()
            .await
            .ok_or(StreamsError::SpaceNotJoined(topic))?;
        // p2panda's state futures are deep, so this runs on its own task.
        let published = tokio::spawn(async move {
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

    /// Open an ephemeral (gossip-only) stream on a topic.
    pub(crate) async fn ephemeral_stream<M>(
        &self,
        topic: Topic,
    ) -> Result<(EphemeralStreamPublisher<M>, EphemeralStreamSubscription<M>), StreamsError>
    where
        M: Serialize + for<'a> Deserialize<'a>,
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

    /// Drop every publisher and the p2panda node, refuse to open any more streams, and fail
    /// every publish still awaiting processing. Still-parked imports are aborted when the
    /// [`Drain`] is dropped.
    pub(crate) async fn shutdown(&self) {
        let mut publishers = self.publishers.lock().await;
        self.shut_down.store(true, Ordering::Release);
        publishers.clear();
        self.in_process.lock().unwrap().clear();
        self.node.write().await.take();
    }
}

/// Every subscription stream merged into one, pulled by the application processor.
///
/// The application processor must never await a publish into a subscribed topic while it is
/// pulling from here: p2panda's per-topic pipeline is bounded all the way through to the
/// subscription, so such a publish can wait on the very drain it is blocking (see
/// `late_joiner_syncing_crossing_replies_can_hit_target_not_found` in `tests/reply_messages.rs`,
/// which hangs this way).
pub(crate) struct TopicDrain {
    /// All subscription streams.
    streams: StreamMap<Topic, Subscriber>,

    processed: Arc<std::sync::Mutex<HashMap<Hash, ProcessedTx>>>,

    command_rx: mpsc::UnboundedReceiver<DrainCommand>,

    /// Import tasks spawned so an import does not block the drain.
    /// Dropped with the drain, aborting any still-parked imports.
    import_tasks: JoinSet<Option<(Topic, ImportError)>>,
}

impl TopicDrain {
    /// Wait for the next event to process, handling subscription changes in the meantime.
    ///
    /// Returns `None` once [`Streams`] has been dropped. Cancel safe.
    pub(crate) async fn next(&mut self) -> Option<ProcessorEvent> {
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

    fn handle_command(&mut self, command: DrainCommand) {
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
        publisher: Publisher,
        stream: Pin<Box<dyn Stream<Item = Operation> + Send>>,
    ) {
        self.import_tasks.spawn(async move {
            let err = publisher.import(stream).await.err()?;
            error!(topic = ?topic.aliased(), ?err, "import stream failed; topic will not receive further mailbox deliveries until unsubscribed");
            Some((topic, err))
        });
    }

    /// The event to hand to the application processor, if `event` is for it.
    fn processor_event(&mut self, topic: Topic, event: TopicEvent) -> Option<ProcessorEvent> {
        match event {
            TopicEvent::Operation { operation, source } => {
                let processed_tx = self.processed.lock().unwrap().remove(&operation.id());
                Some(ProcessorEvent::Operation {
                    operation,
                    source,
                    processed_tx,
                })
            }
            TopicEvent::Failed { hash, reason } => {
                self.fail(hash, reason);
                None
            }
            TopicEvent::SpaceMembersChanged { topic } => {
                Some(ProcessorEvent::SpaceMembersChanged { topic })
            }
            TopicEvent::GroupMembershipOp { header } => {
                Some(ProcessorEvent::GroupMembershipOp { topic, header })
            }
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

    #[error("the body is not of the kind the topic's stream carries")]
    WrongBody(Topic),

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
    use std::time::Duration;

    use futures::future::join_all;
    use p2panda::operation::LogId;
    use p2panda::{Node, Topic};

    use crate::node::streams::{ProcessError, ProcessorEvent, StreamsError, TopicDrain};
    use crate::sealed::SealContext;
    use crate::testing::setup_tracing;
    use crate::{ChatAction, ChatMessageContent, DeviceId, Sealed, SealedEnvelope};

    use super::{TopicOperation, TopicStreams};

    /// What a plain topic's stream carries: a sealed value.
    fn sealed(message: &str) -> SealedEnvelope {
        let key = p2panda::SigningKey::generate();
        let me = DeviceId::from(key.verifying_key());
        let context = SealContext {
            topic: Topic::random(),
            sender: me,
            recipient: me,
        };
        let action = ChatAction::Message(ChatMessageContent::text_only(message));
        Sealed::seal(&action, &key, &context).unwrap().envelope()
    }

    fn carries(operation: &TopicOperation, body: &SealedEnvelope) -> bool {
        match operation {
            TopicOperation::CodeInbox(operation) => operation.message() == body,
            _ => false,
        }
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

        let (alice_streams, alice_drain) = TopicStreams::new(alice, None);
        let (bobbi_streams, bobbi_drain) = TopicStreams::new(bobbi, None);

        // Both alice and bobbi subscribe to topics a & b.
        for topic in [topic_a, topic_b] {
            assert!(alice_streams.subscribe_code_inbox(topic).await.unwrap());
            assert!(bobbi_streams.subscribe_code_inbox(topic).await.unwrap());
        }

        // Alice sends a message into each topic.
        let topic_a_message = sealed("hey from topic a!");
        let topic_b_message = sealed("hey from topic b!");

        let mut processed_futures = vec![];
        for (topic, payload) in [
            (topic_a, topic_a_message.clone()),
            (topic_b, topic_b_message.clone()),
        ] {
            let processed_future = alice_streams
                .publish_code_inbox(topic, "", payload)
                .await
                .unwrap();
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

                if carries(&operation, &topic_a_message) {
                    topic_a_message_received = true;
                }

                if carries(&operation, &topic_b_message) {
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
        let (alice, _alice_drain) = TopicStreams::new(node().await, None);
        let (bobbi, mut bobbi_drain) = TopicStreams::new(node().await, None);
        alice.subscribe_code_inbox(topic).await.unwrap();
        bobbi.subscribe_code_inbox(topic).await.unwrap();

        let _ = mallory_tx.publish("not sealed".to_string()).await.unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let message = sealed("hi");
        let _published = alice
            .publish_code_inbox(topic, "", message.clone())
            .await
            .unwrap();

        let received = tokio::time::timeout(Duration::from_secs(30), bobbi_drain.next())
            .await
            .unwrap();
        let Some(ProcessorEvent::Operation { operation, .. }) = received else {
            panic!("expected an operation");
        };
        assert!(carries(&operation, &message));
    }

    async fn spawn_node() -> Node {
        Node::builder()
            .network_id(Topic::random().into())
            .spawn()
            .await
            .unwrap()
    }

    /// Pull the drain forever, acknowledging every operation as processed.
    fn spawn_acking_drain(mut drain: TopicDrain) -> tokio::task::JoinHandle<()> {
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
        let (streams, drain) = TopicStreams::new(spawn_node().await, None);
        let streams = Arc::new(streams);
        let drain_task = spawn_acking_drain(drain);
        streams.subscribe_code_inbox(topic).await.unwrap();

        let publishes = (0..10).map(|i| {
            let streams = streams.clone();
            tokio::spawn(async move {
                streams
                    .publish_code_inbox(topic, "", sealed(&format!("message {i}")))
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
        let (streams, drain) = TopicStreams::new(node, None);
        let drain_task = spawn_acking_drain(drain);
        streams.subscribe_code_inbox(topic).await.unwrap();

        let mut published = Vec::new();
        for path in [None, Some("/other"), Some("/other"), None] {
            let process_fut = match path {
                Some(path) => streams.publish_code_inbox(topic, path, sealed("hi")).await,
                None => streams.publish_code_inbox(topic, "", sealed("hi")).await,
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
        let (streams, _drain) = TopicStreams::new(spawn_node().await, None);
        let streams = Arc::new(streams);

        let subscribes = (0..4).map(|_| {
            let streams = streams.clone();
            tokio::spawn(async move { streams.subscribe_code_inbox(topic).await.unwrap() })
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
        let (streams, drain) = TopicStreams::new(spawn_node().await, None);
        streams.subscribe_code_inbox(topic).await.unwrap();

        let in_flight = streams
            .publish_code_inbox(topic, "", sealed("never processed"))
            .await
            .unwrap();
        streams.shutdown().await;
        drop(drain);

        assert!(matches!(in_flight.await, Err(ProcessError::ProcessorGone)));
        assert!(matches!(
            streams
                .publish_code_inbox(topic, "", sealed("after shutdown"))
                .await,
            Err(StreamsError::ShutDown)
        ));
        assert!(matches!(
            streams.subscribe_code_inbox(topic).await,
            Err(StreamsError::ShutDown)
        ));
    }
}
