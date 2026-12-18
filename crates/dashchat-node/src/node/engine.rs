//! What the application is built on.

use futures::StreamExt;
use tokio_stream::wrappers::ReceiverStream;
use tracing::debug;

use crate::TopicType;
use crate::stores::EngineCommand;
use crate::topic::AutoRegisteredTopic;

use super::*;

/// Topics and their streams, stored operations, spaces and their keys,
/// mailboxes, presence and blobs. The engine knows nothing of chats,
/// contacts or profiles: reducers ask things of it with [`EngineCommand`]s,
/// worded in its own terms.
#[derive(Clone)]
pub struct Engine {
    pub op_store: OpStore,
    pub mailboxes: Mailboxes<MailboxOperation, OpStore>,
    pub online_peers: OnlinePeers,
    pub config: NodeConfig,
    pub local_store: LocalStore,
    pub(super) streams: Arc<Streams>,
    pub(super) topic_subscribed_tx: Option<mpsc::Sender<TopicId>>,
    /// `None` when [`NodeConfig::enable_blob_sync`] is off (the iOS push
    /// extension), which only reads the operation to build a notification and
    /// never touches media blobs. Skipping it avoids opening the iroh-blobs
    /// `redb` metadata store — whose exclusive single-process lock the always-on
    /// main app holds, which would otherwise deadlock the extension's node build.
    pub(super) blob_sync: Option<BlobSync>,
    pub(super) blob_decrypt_index: BlobDecryptIndex,
}

impl Engine {
    /// Run a command a reducer left. `None` for the one command the engine
    /// can not run by itself yet, which is handed back.
    pub(super) async fn run(
        &self,
        command: EngineCommand,
    ) -> anyhow::Result<Option<EngineCommand>> {
        match command {
            EngineCommand::JoinSpace { topic, space } => {
                self.join_space(ChatId::from_topic_id(topic), space)
                    .await
                    .context("failed to join a space")?;
            }
            EngineCommand::SaveKeybundle { keybundle } => {
                self.save_keybundle(keybundle).await?;
            }
            EngineCommand::FetchMedia {
                topic,
                author,
                op,
                media,
            } => {
                let Some(blob_sync) = &self.blob_sync else {
                    return Ok(None);
                };
                self.blob_decrypt_index.insert_blobs(topic, &media);
                for item in media.iter() {
                    blob_sync
                        .add_to_fetch_pool(topic, author, op, item.hash())
                        .await?;
                }
            }
            // Dropping a body also drops the blobs it named, which takes
            // reading it as a chat message.
            command @ EngineCommand::DropBodies { .. } => return Ok(Some(command)),
        }
        Ok(None)
    }

    pub async fn join_space(&self, chat_id: ChatId, space_type: SpaceType) -> anyhow::Result<()> {
        tracing::info!(?chat_id, "joined space");
        self.register_and_join_space(chat_id, space_type).await?;
        self.join_presence(chat_id).await?;
        Ok(())
    }

    pub async fn save_keybundle(&self, keybundle: p2panda::spaces::Member) -> anyhow::Result<()> {
        self.streams
            .p2panda()
            .with_node(async |node| node.register_member(keybundle).await)
            .await??;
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

        let space = self.local_store.topic_type(topic).await?;
        let space = space
            .and_then(TopicType::as_space)
            .with_context(|| format!("topic {:?} is not held as a space", topic.aliased()))?;
        self.streams.join_space(topic, space).await?;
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
