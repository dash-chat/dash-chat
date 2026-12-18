use anyhow::anyhow;
use derive_more::derive::From;
use futures::StreamExt;
use p2panda::NodeId;
use p2panda::operation::Header;
use p2panda::streams::{ProcessedOperation, Source};

use crate::{TopicOperation, TopicType};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::error::TrySendError;
use tokio_stream::wrappers::ReceiverStream;
use tracing::{debug, error, warn};

use crate::AckedOp;
use crate::Log;
use crate::OpReference;
use crate::node::publish::warn_if_slow;
use crate::node::streams::{
    Body, Drains, ProcessedTx, ProcessorError, ProcessorEvent, Space, TopicDrain,
};
use crate::stores::{
    EngineCommand, FollowUp, Outcome, ProjectionError, SpaceType, TombstoneReason,
};
use crate::topic::AutoRegisteredTopic;

use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, From)]
pub enum Notification {
    Op(OpNotification),
    System(SystemNotification),
}

impl Notification {
    pub fn op(&self) -> Option<&OpNotification> {
        if let Notification::Op(operation) = self {
            Some(operation)
        } else {
            None
        }
    }

    pub fn system(&self) -> Option<&SystemNotification> {
        if let Notification::System(system) = self {
            Some(system)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OpNotification {
    pub topic: TopicId,
    #[serde(with = "crate::header_serde")]
    pub header: Header,
    pub payload: Option<Payload>,
    /// What payloads name this operation by. It outlives the payload: a
    /// tombstoned operation still has to be found by those naming it.
    pub reference: Option<OpReference>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum SystemNotification {
    /// A group chat was added: its creator introduced the initial members.
    GroupChatAdded { chat_id: ChatId },
    /// Members of a group chat were added, removed, promoted or demoted.
    GroupMembersChanged { chat_id: ChatId },
    /// A group-auth op on `topic`'s space. It lives on the group log, not the
    /// chat log the frontend reads, so it is never announced as an operation.
    Membership {
        topic: TopicId,
        #[serde(with = "crate::header_serde")]
        header: Header,
    },
    /// Devices were introduced as belonging to agents.
    AgentsIntroduced { agents: BTreeMap<DeviceId, AgentId> },
    /// A device published a newer profile. `agent_id` is absent while the
    /// device's agent is still unknown.
    ProfileChanged {
        device_id: DeviceId,
        agent_id: Option<AgentId>,
    },
    /// A new tombstone has been created.
    Tombstones {
        chat: ChatRef,
        hashes: BTreeSet<Hash>,
        reason: TombstoneReason,
    },
    /// The contact request between us and `peer` was accepted, by either
    /// side: `chat_id` is the space their direct chat takes place in.
    DirectChatAccepted { peer: DeviceId, chat_id: ChatId },
    /// New delivery acknowledgements were recorded for a chat topic. `acks`
    /// carries only the entries that changed, already filtered to ackers of a
    /// different agent than the author, so consumers can fold it into their
    /// delivered state (max seq per author) without re-querying.
    MessageAcks {
        chat: ChatRef,
        acks: BTreeMap<DeviceId, AckedOp>,
    },
}

impl Node {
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

    /// Create a space we own, persist it for restart, and import its mailbox stream.
    pub(crate) async fn create_and_register_space(
        &self,
        space_type: SpaceType,
    ) -> anyhow::Result<(ChatId, Space<ChatPayload>)> {
        let (chat_id, space) = self.streams.chats.create_space().await?;
        self.register_created_space(chat_id, space, space_type)
            .await
    }

    #[cfg(feature = "testing")]
    pub(crate) async fn create_and_register_space_at(
        &self,
        chat_id: ChatId,
        space_type: SpaceType,
    ) -> anyhow::Result<(ChatId, Space<ChatPayload>)> {
        let (_, space) = self.streams.chats.create_space_at(*chat_id).await?;
        self.register_created_space(chat_id, space, space_type)
            .await
    }

    async fn register_created_space(
        &self,
        chat_id: ChatId,
        space: Space<ChatPayload>,
        space_type: SpaceType,
    ) -> anyhow::Result<(ChatId, Space<ChatPayload>)> {
        let topic: TopicId = chat_id.into();
        self.local_store
            .register_space_as_subscribed(chat_id, space_type)
            .await?;
        self.import_mailbox_stream(topic).await?;
        self.notify_topic_subscribed(topic).await;
        Ok((chat_id, space))
    }

    pub(crate) async fn join_presence(&self, chat_id: ChatId) -> anyhow::Result<()> {
        if !self.config.enable_p2p {
            return Ok(());
        }
        self.online_peers.join(*chat_id).await?;
        Ok(())
    }

    /// Internal function to start the necessary tasks for processing network activity
    /// for a given topic.
    ///
    /// This must be called:
    /// - when creating a new group chat
    /// - when initializing the node, for each existing group chat
    #[tracing::instrument(skip(self), fields(topic = ?topic.aliased()))]
    pub(crate) async fn initialize_stream(&self, topic: TopicId) -> anyhow::Result<()> {
        topic.alias_numbered();

        tracing::info!(topic = ?topic.aliased(), "initialize topic");

        self.subscribe_to_stream(topic).await?;
        self.import_mailbox_stream(topic).await?;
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

    /// Subscribe to a non-Space topic stream.
    async fn subscribe_to_stream(&self, topic: TopicId) -> anyhow::Result<()> {
        debug!(topic = ?topic.aliased(), "subscribe to stream");

        self.streams.inboxes.subscribe(topic.into()).await?;
        self.notify_topic_subscribed(topic).await;
        Ok(())
    }

    /// Tell the host (push notifications) that this node now receives traffic for a topic.
    async fn notify_topic_subscribed(&self, topic: TopicId) {
        if let Some(tx) = &self.topic_subscribed_tx {
            let _ = tx.send(topic).await;
        }
    }

    /// Import external operation stream from a mailbox, unless it is already imported.
    pub(super) async fn import_mailbox_stream(&self, topic: TopicId) -> anyhow::Result<()> {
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

    pub(super) async fn import_stream(
        &self,
        topic: TopicId,
        stream: std::pin::Pin<Box<dyn futures::Stream<Item = Operation> + Send>>,
    ) -> anyhow::Result<()> {
        self.streams.import(topic.into(), stream).await?;
        Ok(())
    }

    /// Spawn a task for application layer processing of received operations.
    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me=?self.device_id().aliased())))]
    pub(super) fn spawn_application_processor_task(
        &self,
        drains: Drains,
        mut cancel_rx: mpsc::Receiver<()>,
    ) -> tokio::task::JoinHandle<()> {
        let node = self.clone();

        tokio::spawn(async move {
            let (stop_tx, stop) = tokio::sync::watch::channel(false);
            let loops = futures::future::join3(
                node.process_drain(drains.chats, stop.clone()),
                node.process_drain(drains.device_groups, stop.clone()),
                node.process_drain(drains.inboxes, stop),
            );
            tokio::pin!(loops);
            tokio::select! {
                _ = &mut loops => {}
                Some(()) = cancel_rx.recv() => {
                    tracing::info!("stream processing loop cancelled");
                    let _ = stop_tx.send(true);
                    loops.await;
                }
            }

            tracing::info!("stream processing loop finished");
        })
    }

    /// Handle the events of the topics that carry `M`, one at a time, until
    /// the streams are gone or `stop` is set. Topics that carry something
    /// else are handled side by side with these.
    async fn process_drain<M>(
        &self,
        mut drain: TopicDrain<M>,
        mut stop: tokio::sync::watch::Receiver<bool>,
    ) where
        M: Body + Into<Payload>,
    {
        loop {
            let event = tokio::select! {
                event = drain.next() => event,
                _ = stop.changed() => break,
            };
            if !self.handle_processor_event(event).await {
                break;
            }
        }
    }

    /// Handle one event of a topic's stream. `false` once the streams are gone.
    async fn handle_processor_event<M>(&self, event: Option<ProcessorEvent<M>>) -> bool
    where
        M: Body + Into<Payload>,
    {
        let node = self;
        let Some(event) = event else {
            return false;
        };
        match event {
            ProcessorEvent::Operation {
                operation,
                source,
                processed_tx,
            } => {
                // A stalled processor stalls p2panda's bounded pipeline, so this
                // is the only early warning that it has fallen behind.
                warn_if_slow(
                    "processing an operation",
                    node.process_operation(operation, source, processed_tx),
                )
                .await;
            }
            ProcessorEvent::GroupMembershipOp { topic, header } => {
                if let Err(err) = node.record_my_membership(topic.into(), &header).await {
                    error!(?err, "failed to record a membership change of ours");
                }
                node.notify(
                    SystemNotification::Membership {
                        topic: topic.into(),
                        header,
                    }
                    .into(),
                );
            }
            ProcessorEvent::SpaceMembersChanged { topic } => {
                if let Err(err) = node.notify_group_members_changed(topic).await {
                    warn!(topic = ?topic.aliased(), ?err, "failed to announce a membership change");
                }
                node.spawn_missing_profile_push(ChatId::from_topic_id(topic.into()));
            }
            ProcessorEvent::ImportFailed { topic, error } => {
                error!(topic = ?topic.aliased(), ?error, "import failed; unsubscribing topic from mailbox so it can be re-imported on retry");
                if let Err(err) = node.mailboxes.unsubscribe(topic).await {
                    error!(topic = ?topic.aliased(), ?err, "failed to unsubscribe topic after import failure");
                }
            }
        }
        true
    }

    /// Keep when a group operation let this device into a chat or out of it:
    /// the messages projection hides what was written while we were out.
    async fn record_my_membership(&self, topic: TopicId, header: &Header) -> anyhow::Result<()> {
        let Some(action) = crate::membership::membership_action(header) else {
            return Ok(());
        };
        let Some(member) = crate::membership::membership_after(&action, self.device_id()) else {
            return Ok(());
        };
        self.projection
            .record_my_membership(
                ChatId::from_topic_id(topic),
                header.hash(),
                header.extensions.timestamp().into(),
                member,
            )
            .await?;
        self.messages_changed(ChatRef::Group(ChatId::from_topic_id(topic)));
        Ok(())
    }

    /// Process one received operation, resolve its `processed_tx` with the result, and acknowledge
    /// it if processing succeeded so that a failed operation is replayed another time.
    async fn process_operation<M: Body + Into<Payload>>(
        &self,
        operation: ProcessedOperation<M>,
        source: Source,
        processed_tx: Option<ProcessedTx>,
    ) {
        tracing::info!(op = ?operation.id().aliased(), topic = ?operation.topic().aliased(), "operation processing");

        let header = operation.processed().header();
        let log = Log::new(operation.author().into(), header.extensions.log_id());
        let blocked = self.blocked_logs.lock().unwrap().contains(&log);
        let result = if blocked {
            Err(ProcessorError::App(
                "an earlier operation of this log failed".to_string(),
            ))
        } else if self.recorded_for_app(&operation).await {
            let payload: Payload = operation.message().clone().into();
            let operation =
                TopicOperation::new(operation.topic(), operation.processed().operation.clone());
            self.process_app(&operation, &payload, &source)
                .await
                .map_err(|err| ProcessorError::App(err.to_string()))
        } else {
            Err(ProcessorError::System(
                "failed to record the operation for the app".to_string(),
            ))
        };

        if let Some(processed_tx) = processed_tx
            && processed_tx
                .send(
                    result
                        .clone()
                        .map(|()| operation.processed().header().clone()),
                )
                .is_err()
        {
            error!("processed_tx send error");
        }

        if let Err(err) = result {
            error!(
                ?err,
                ?log,
                "process operation error; the log is held until restart"
            );
            self.blocked_logs.lock().unwrap().insert(log);
            return;
        }

        if let Err(err) = self.ack_operation(&operation).await {
            error!(?err, "failed to acknowledge operation");
        }
    }

    /// As the push extension, record `operation` for the app to process too,
    /// unless the app acknowledged it already or authored it. Done before
    /// processing it, so the record outlives the extension being killed
    /// mid-way; returns whether to go on processing, since acknowledging an
    /// unrecorded operation would hide it from the app for good.
    async fn recorded_for_app<M>(&self, operation: &ProcessedOperation<M>) -> bool {
        if !self.config.record_processed_operations {
            return true;
        }
        let author = DeviceId::from(operation.author());
        if author == self.device_id() {
            return true;
        }
        let topic = TopicId::from(operation.topic());
        let header = operation.processed().header();
        let recorded = async {
            let acked = self
                .op_store
                .acked_log_height(&topic, &author, &header.extensions.log_id())
                .await?;
            if acked.is_some_and(|acked| acked >= header.seq_num) {
                return anyhow::Ok(());
            }
            self.local_store
                .record_extension_processed_operation(operation.id(), topic)
                .await
        }
        .await;
        match recorded {
            Ok(()) => true,
            Err(err) => {
                error!(
                    ?err,
                    "failed to record an operation for the app to process; leaving it unprocessed"
                );
                false
            }
        }
    }

    async fn ack_operation<M: Body>(
        &self,
        operation: &ProcessedOperation<M>,
    ) -> anyhow::Result<()> {
        // Mark the operation as processed so it can be awaited by
        // [`crate::testing::PollConfig::consistency`]
        #[cfg(feature = "testing")]
        self.op_store
            .mark_op_processed(operation.topic(), &operation.id());

        // Acknowledge the operation now that application-layer
        // processing has finished. The node uses an `Explicit`
        // ack policy, so this persisted ack is what makes the
        // operation eligible for mailbox transmission (see
        // `OpStore::acked_log_height`).
        operation.ack().await?;
        if self.config.import_recorded_operations
            && let Err(err) = self
                .local_store
                .forget_extension_processed_operation(&operation.id())
                .await
        {
            // At worst the operation is imported once more.
            warn!(
                ?err,
                "failed to forget an operation the push extension recorded"
            );
        }

        if DeviceId::from(operation.author()) == self.device_id() {
            let log_id = operation.processed().header().extensions.log_id();
            let log = Log::new(self.device_id(), log_id);
            self.mailboxes
                .publish_fast_push(operation.topic(), log)
                .await;
        }

        Ok(())
    }

    /// Enforce the topic's tombstone set on a received operation: if its hash
    /// has been tombstoned, drop its stored payload so it is never persisted or
    /// synced onward. The operation arrives here already written to the op
    /// store (by peers or by mailbox sync), so this deletes the body after the
    /// fact.
    //
    // TODO: when device groups exist, test that tombstones are enforced across devices.
    async fn enforce_tombstone(&self, topic: TopicId, hash: Hash) -> anyhow::Result<bool> {
        if !self.projection.is_tombstoned(topic, hash).await? {
            return Ok(false);
        }
        let Some(tombstoned_op) = self.op_store.get_operation(&hash).await? else {
            return Ok(false);
        };
        self.unprocess_app(&tombstoned_op).await?;
        self.op_store.delete_body(&hash).await?;
        Ok(true)
    }

    /// Run the commands a reducer left for the engine, in the order it gave them.
    async fn run_commands(&self, commands: Vec<EngineCommand>) -> anyhow::Result<()> {
        for command in commands {
            match command {
                EngineCommand::DropBodies { topic, hashes } => {
                    for hash in hashes {
                        self.enforce_tombstone(topic, hash).await?;
                    }
                }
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
                        continue;
                    };
                    self.blob_decrypt_index.insert_blobs(topic, &media);
                    for item in media.iter() {
                        blob_sync
                            .add_to_fetch_pool(topic, author, op, item.hash())
                            .await?;
                    }
                }
            }
        }
        Ok(())
    }

    async fn run_follow_ups(&self, follow_ups: Vec<FollowUp>) -> anyhow::Result<()> {
        for follow_up in follow_ups {
            match follow_up {
                FollowUp::AnswerCrossedRequests { peer } => {
                    self.answer_crossed_requests_with(peer).await?;
                }
                FollowUp::MarkAckDirty { chat } => self.mark_ack_topic_dirty(chat),
                FollowUp::ReplayPreaccept { peer } => self.spawn_preaccept_replay(peer),
                FollowUp::CompleteAcceptedContact { peer } => {
                    self.on_direct_chat_accepted(peer).await?;
                }
            }
        }
        Ok(())
    }

    /// Filter out operations whose payloads are not able to be deleted.
    pub(crate) fn is_tombstoneable(payload: &ChatPayload) -> bool {
        matches!(
            payload,
            ChatPayload::Message(_) | ChatPayload::EditMessage { .. }
        )
    }

    /// Undo the effects of processing an app-layer operation,
    /// reverting to a state as if the operation were never processed.
    /// This is done when an operation payload is deleted.
    /// Only tombstoneable operations can be unprocessed.
    pub(crate) async fn unprocess_app(&self, operation: &ReadOperation) -> anyhow::Result<()> {
        // An operation we can not read was never processed.
        let Ok(Some(body)) = &operation.body else {
            return Ok(());
        };
        // Only what was written in a chat is ever tombstoned.
        let Ok(payload) = ChatPayload::try_from_body(body) else {
            return Ok(());
        };
        if Self::is_tombstoneable(&payload) {
            match payload {
                ChatPayload::Message(m) => {
                    let author = operation.header.verifying_key;
                    let log_id = operation.header.extensions.log_id();
                    let topic = crate::topic::resolve_application_topic(
                        &self.op_store.store,
                        &author,
                        &log_id,
                    )
                    .await?
                    .ok_or_else(|| {
                        anyhow!(
                            "failed to resolve topic for operation. this is a bug. author: {:?}, log: {:?}",
                            author.aliased(),
                            log_id.aliased()
                        )
                    })?;

                    if let (Some(media), Some(blob_sync)) = (m.media(), &self.blob_sync) {
                        let hashes: Vec<_> = media.iter().map(|item| item.hash()).collect();
                        self.blob_decrypt_index.remove(&hashes);
                        let is_own = DeviceId::from(author) == self.device_id();
                        if let Err(err) = self
                            .mailboxes
                            .blob_tracker()
                            .remove_all_mailboxes(&hashes)
                            .await
                        {
                            tracing::warn!(?err, "failed to clear unfetched blob rows on delete");
                        }
                        blob_sync
                            .delete_blobs(topic, author.into(), operation.hash, hashes, is_own)
                            .await;
                    }
                }
                _ => {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    async fn process_app(
        &self,
        operation: &TopicOperation,
        payload: &Payload,
        source: &Source,
    ) -> anyhow::Result<()> {
        self.register_bootstrap(operation, source).await?;
        let header = operation.header();

        let Some(topic_op) = self.topic_op(operation, payload).await? else {
            tracing::info!(op = ?operation.id().aliased(), "operation does not fit its topic");
            return Ok(());
        };

        // If an operation is invalidated by the projection layer, we don't process it,
        // but still allow it to be acknowledged as processed.
        let scope = self.projection.begin().await?;
        let reduced = scope
            .reduce(self.agent_id(), self.device_id(), operation, &topic_op)
            .await;
        let outcome = match reduced {
            Ok(reduced) => {
                let (commands, follow_ups) = scope.commit().await?;
                self.run_commands(commands).await?;
                self.run_follow_ups(follow_ups).await?;
                for event in reduced.events {
                    self.notify_system_event(event).await?;
                }
                if let Some(chat) = reduced.changed_chat {
                    self.messages_changed(chat);
                }
                reduced.outcome
            }

            // Don't process but allow the log to proceed.
            Err(ProjectionError::InvalidOp(msg)) => {
                tracing::info!(msg, "invalid operation");
                return Ok(());
            }

            // Bubble up the error: the log won't proceed.
            Err(ProjectionError::Any(err)) => {
                return Err(err);
            }
        };

        // A preaccept operation is processed as the chat operation it carries,
        // in the direct chat it was written for.
        let preaccept = topic_op.preaccept();
        let topic = match preaccept {
            Some(op) => self.projection.current_chat_id(op.chat_id).await?.into(),
            None => operation.topic(),
        };
        let preaccept_payload = preaccept.map(|op| Payload::Chat(op.payload.clone()));
        let hash = operation.id();
        let payload = preaccept_payload.as_ref().unwrap_or(payload);

        match outcome {
            Outcome::Applied => {}
            // The frontend learns the operation exists, never its content.
            Outcome::Tombstoned => {
                self.notify_header(topic, header).await?;
                return Ok(());
            }
            Outcome::IgnoredEdit => return Ok(()),
        }

        tracing::debug!(hash = ?hash.aliased(), "processed operation");

        // For all message types except groups control messages notify that a new payload has been
        // received.

        // @TODO: the application layer is informed of all events here even if something in the
        // processing resulted in an error. It might be required that the frontend is also
        // informed of any errors or these events are not even forwarded.

        self.notify_payload(topic, operation.header(), payload)
            .await?;

        Ok(())
    }

    async fn register_bootstrap(
        &self,
        operation: &TopicOperation,
        source: &Source,
    ) -> anyhow::Result<()> {
        // Dash Chat relies on mailbox servers for discovering bootstrap
        // nodes over the internet. Any operations we're sent from an
        // external stream is assumed to come from a mailbox, and we
        // attempt to register all authors we find as bootstrap nodes.
        //
        // @TODO: This is a temp solution and not a recommended way to
        // discover bootstraps because 1) not all authors will be online
        // and contactable for bootstrapping, 2) it locks all peers into
        // using the same relay. A better approach would be to have
        // mailbox servers notify connected nodes of each-others presence
        // via a dedicated channel.
        if let Source::ExternalStream { .. } = source {
            let node_id: NodeId = operation.author().into();
            self.register_bootstrap_node(node_id).await?;
        }

        Ok(())
    }

    /// Give p2panda a node's address on the shared relay, unless it already
    /// knows the node, so discovery can reach it. Deduplicated so repeated
    /// calls are cheap. Used
    /// both for mailbox-stream authors and for a freshly-scanned contact, the
    /// latter letting two nodes connect directly over the internet (relay +
    /// pkarr) without depending on a mutually-reachable mailbox.
    pub(crate) async fn register_bootstrap_node(&self, node_id: NodeId) -> anyhow::Result<()> {
        // In no-p2p mode we never register peers as bootstrap nodes, so direct
        // iroh connections between Dash Chat clients are never established. All
        // communication flows through mailbox servers.
        if !self.config.enable_p2p {
            return Ok(());
        }

        if !self
            .registered_bootstraps
            .lock()
            .await
            .insert((node_id, RELAY_URL.clone()))
        {
            return Ok(());
        }

        debug!(node_id = %node_id, "add bootstrap node");
        self.streams
            .p2panda()
            .register_bootstrap(node_id, RELAY_URL.clone())
            .await?;
        Ok(())
    }

    /// Notify the frontend of an operation without its payload. Used when the
    /// op's body has been tombstoned: the frontend must learn the op exists (so
    /// it refetches and renders the body-less op) but must never receive the
    /// deleted content.
    pub async fn notify_header(&self, topic: TopicId, header: &Header) -> anyhow::Result<()> {
        self.notify(
            OpNotification {
                topic,
                header: header.clone(),
                payload: None,
                reference: self.recorded_op_reference(topic, header.hash()).await?,
            }
            .into(),
        );
        Ok(())
    }

    pub async fn notify_payload(
        &self,
        topic: TopicId,
        header: &Header,
        payload: &Payload,
    ) -> anyhow::Result<()> {
        self.notify(
            OpNotification {
                topic,
                header: header.clone(),
                payload: Some(payload.clone()),
                reference: self.recorded_op_reference(topic, header.hash()).await?,
            }
            .into(),
        );
        Ok(())
    }

    /// Tell the frontend a group chat's membership changed. Membership changes
    /// of other spaces (direct chats, the device group) are of no interest to it.
    async fn notify_group_members_changed(&self, topic: TopicId) -> anyhow::Result<()> {
        let chat_id = ChatId::from_topic_id(topic);
        if self.projection.is_group_chat(chat_id).await? {
            self.notify_system_event(SystemNotification::GroupMembersChanged { chat_id })
                .await?;
            let members = self.space_members(topic).await?;
            let introduced = self
                .projection
                .introduce_devices(members.into_iter().map(|(member, _)| member))
                .await?;
            self.notify_system_event(introduced).await?;
        }
        Ok(())
    }

    /// What follows from the projection accepting the contact request between
    /// us and `peer`, which it does when it reduces a `ContactRequestAccept`:
    /// our own if we accepted, theirs if they did.
    ///
    /// A read-only node (the push extension) establishes the contact's topics
    /// so it can notify on their messages, and leaves the rest to the app,
    /// which reduces the operation again when it imports the extension's
    /// records.
    async fn on_direct_chat_accepted(&self, peer: DeviceId) -> anyhow::Result<()> {
        self.establish_contact(peer).await?;
        self.spawn_complete_accepted_request(peer).await?;
        self.spawn_preaccept_replay(peer);
        Ok(())
    }

    /// Run [`Self::complete_accepted_request`] in the background: publishing
    /// needs the processor this is called from.
    pub(crate) async fn spawn_complete_accepted_request(
        &self,
        peer: DeviceId,
    ) -> anyhow::Result<()> {
        if self.config.read_only {
            return Ok(());
        }
        let Some(agent_id) = self.lookup_contact(peer).await? else {
            return Ok(());
        };
        let node = self.clone();
        tokio::spawn(async move {
            if let Err(err) = node.complete_accepted_request(peer, agent_id).await {
                tracing::error!(?err, "failed to complete an accepted contact request");
            }
        });
        Ok(())
    }

    pub(super) async fn notify_system_event(
        &self,
        event: SystemNotification,
    ) -> anyhow::Result<()> {
        self.notify(event.into());
        Ok(())
    }

    /// Hand a notification to the frontend without waiting on it: the processor drives
    /// p2panda's bounded pipeline, so a webview that stops draining must not stall sync.
    fn notify(&self, notification: Notification) {
        let Some(notification_tx) = &self.notification_tx else {
            return;
        };
        match notification_tx.try_send(notification) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                warn!("notification channel full (frontend not draining), dropping notification")
            }
            Err(TrySendError::Closed(_)) => warn!("notification channel closed"),
        }
    }
}
