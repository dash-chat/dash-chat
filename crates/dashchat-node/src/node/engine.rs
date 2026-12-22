//! What the application is built on.

use futures::StreamExt;
use tokio_stream::wrappers::ReceiverStream;
use tracing::debug;

use crate::stores::EngineCommand;
use crate::topic::AutoRegisteredTopic;

use super::*;

/// Topics and their streams, spaces, mailboxes and presence. The engine
/// knows nothing of chats, contacts or profiles: reducers ask things of it
/// with [`EngineCommand`]s, worded in its own terms.
#[derive(Clone)]
pub struct Engine {
    pub mailboxes: Mailboxes<MailboxOperation, OpStore>,
    pub online_peers: OnlinePeers,
    pub config: NodeConfig,
    pub local_store: LocalStore,
    pub(super) streams: Arc<TopicStreams>,
    pub(super) topic_subscribed_tx: Option<mpsc::Sender<TopicId>>,
}

impl Engine {
    /// Run a command a reducer left.
    pub(super) async fn run(&self, command: EngineCommand) -> anyhow::Result<()> {
        match command {
            EngineCommand::JoinSpace { topic, space } => self
                .join_space(ChatId::from_topic_id(topic), space)
                .await
                .context("failed to join a space"),
        }
    }

    pub async fn join_space(&self, chat_id: ChatId, space_type: SpaceType) -> anyhow::Result<()> {
        tracing::info!(?chat_id, "joined space");
        self.register_and_join_space(chat_id, space_type).await?;
        self.join_presence(chat_id).await?;
        Ok(())
    }

    /// Register a topic as subscribed in the database, and initialize it.
    /// When the node restarts, the topic will be rejoined as a space by
    /// [`Self::initialize_space`]: every auto-registered topic is a space.
    ///
    /// Note that some topics are excluded from automatic registration, such as inbox topics.
    /// They have to be registered separately with extra context.
    ///
    /// Idempotent.
    #[tracing::instrument(skip(self), fields(topic = ?topic.aliased()))]
    pub(crate) async fn register_and_join_space<K: AutoRegisteredTopic>(
        &self,
        topic: Topic<K>,
        space: SpaceType,
    ) -> anyhow::Result<()> {
        self.local_store
            .register_space_as_subscribed(topic, space)
            .await?;
        self.initialize_space(*topic).await?;
        Ok(())
    }

    pub(crate) async fn join_presence(&self, chat_id: ChatId) -> anyhow::Result<()> {
        if !self.config.enable_p2p {
            return Ok(());
        }
        self.online_peers.join(*chat_id).await?;
        Ok(())
    }

    /// Rejoin a registered space on node startup and import its mailbox stream.
    #[tracing::instrument(skip(self), fields(topic = ?topic.aliased()))]
    pub(crate) async fn initialize_space(&self, topic: TopicId) -> anyhow::Result<()> {
        topic.alias_numbered();
        tracing::info!(topic = ?topic.aliased(), "initialize space");

        self.streams.join_space(topic).await?;
        self.import_mailbox_stream(topic).await?;
        self.notify_topic_subscribed(topic).await;
        Ok(())
    }

    /// Tell the host (push notifications) that this node now receives traffic for a topic.
    pub(crate) async fn notify_topic_subscribed(&self, topic: TopicId) {
        if let Some(tx) = &self.topic_subscribed_tx {
            let _ = tx.send(topic).await;
        }
    }

    /// Import external operation stream from a mailbox, unless it is already imported.
    pub(crate) async fn import_mailbox_stream(&self, topic: TopicId) -> anyhow::Result<()> {
        let Some(mailbox_rx) = self.mailboxes.subscribe(topic.into()).await? else {
            return Ok(());
        };
        debug!(topic = ?topic.aliased(), "import mailbox stream");

        let stream = Box::pin(ReceiverStream::new(mailbox_rx).map(Operation::from));
        self.import_stream(topic, stream).await?;

        // What the topic already holds is waiting in the mailbox: fetch it
        // now rather than at the next scheduled poll.
        self.mailboxes.request_sync(Some(topic.into())).await;
        Ok(())
    }

    pub(crate) async fn import_stream(
        &self,
        topic: TopicId,
        stream: std::pin::Pin<Box<dyn futures::Stream<Item = Operation> + Send>>,
    ) -> anyhow::Result<()> {
        self.streams.import(topic.into(), stream).await?;
        Ok(())
    }
}
