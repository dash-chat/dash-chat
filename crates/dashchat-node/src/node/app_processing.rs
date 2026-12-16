use anyhow::anyhow;
use derive_more::derive::From;
use futures::StreamExt;
use p2panda::NodeId;
use p2panda::operation::Header;
use p2panda::streams::{ProcessedOperation, Source};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::error::TrySendError;
use tokio_stream::wrappers::ReceiverStream;
use tracing::{debug, error, warn};

use crate::AckedOp;
use crate::Log;
use crate::OpReference;
use crate::forward_edit_closure;
use crate::node::publish::warn_if_slow;
use crate::node::streams::{ProcessedTx, Processor, ProcessorError, Space, TopicOperation};
use crate::node::topic_ops::{SpaceBody, StreamBody};
use crate::stores::{
    BadUseOfNode, CodeInboxSide, ProjectionError, ReplyInboxSide, TombstoneReason,
};
use crate::topic::SpaceTopicId;
use crate::{
    AcceptedChatAction, CodeInboxOp, ContactAcceptOp, ContactRequestOp, DeviceGroupAction,
    DirectChatAction, GroupChatAction, SealedEnvelope, TopicOp,
};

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
    #[tracing::instrument(skip(self, topic))]
    pub(crate) async fn register_and_join_space(
        &self,
        topic: impl SpaceTopicId,
        space_type: SpaceType,
    ) -> anyhow::Result<()> {
        self.local_store
            .register_space_as_subscribed(topic, space_type)
            .await?;
        // A topic keeps the type it was first stored with, and its stream
        // carries what that type does.
        let topic: TopicId = topic.into();
        let stored = self.local_store.topic_type(topic).await?;
        let space_type = stored.and_then(TopicType::as_space).unwrap_or(space_type);
        self.initialize_space(topic, space_type).await?;
        Ok(())
    }

    /// Create a space we own, persist it for restart, and import its mailbox stream.
    pub(crate) async fn create_and_register_space(
        &self,
        space_type: SpaceType,
    ) -> anyhow::Result<(ChatId, Space)> {
        self.create_and_register_space_at(None, space_type).await
    }

    /// As [`Self::create_and_register_space`], at an id of our choosing if
    /// `at` is set.
    pub(crate) async fn create_and_register_space_at(
        &self,
        at: Option<ChatId>,
        space_type: SpaceType,
    ) -> anyhow::Result<(ChatId, Space)> {
        match space_type {
            SpaceType::DirectChat => self.create_space_of::<DirectChatAction>(at).await,
            SpaceType::GroupChat => self.create_space_of::<GroupChatAction>(at).await,
            SpaceType::DeviceGroup => self.create_space_of::<DeviceGroupAction>(at).await,
        }
    }

    /// Create a space whose operations carry an `M`. Its stream is read only
    /// once the topic is stored with its type, which is what reading an
    /// operation of it goes by.
    async fn create_space_of<M: SpaceBody>(
        &self,
        at: Option<ChatId>,
    ) -> anyhow::Result<(ChatId, Space)> {
        let at = at.map(|chat_id| *chat_id);
        let created = self.streams.create_space_at::<M>(at).await?;
        let chat_id = ChatId::from_topic_id(created.topic());
        let topic: TopicId = chat_id.into();
        self.local_store
            .register_space_as_subscribed(chat_id, M::SPACE_TYPE)
            .await?;
        let space = self.streams.start(created, self.clone()).await?;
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
    pub(crate) async fn initialize_space(
        &self,
        topic: TopicId,
        space_type: SpaceType,
    ) -> anyhow::Result<()> {
        topic.alias_numbered();
        tracing::info!(topic = ?topic.aliased(), "initialize space");

        let topic_id = topic.into();
        let node = self.clone();
        match space_type {
            SpaceType::DirectChat => {
                let joining = self.streams.join_space::<DirectChatAction>(topic_id, node);
                joining.await?;
            }
            SpaceType::GroupChat => {
                let joining = self.streams.join_space::<GroupChatAction>(topic_id, node);
                joining.await?;
            }
            SpaceType::DeviceGroup => {
                let joining = self.streams.join_space::<DeviceGroupAction>(topic_id, node);
                joining.await?;
            }
        };
        self.import_mailbox_stream(topic).await?;
        self.notify_topic_subscribed(topic).await;
        Ok(())
    }

    /// Subscribe to the stream of an inbox we hold, as the type of inbox we
    /// hold it as.
    async fn subscribe_to_stream(&self, topic: TopicId) -> anyhow::Result<()> {
        debug!(topic = ?topic.aliased(), "subscribe to stream");

        let node = self.clone();
        match self.local_store.topic_type(topic).await? {
            Some(TopicType::CodeInbox) => {
                let subscribing = self.streams.subscribe::<SealedEnvelope>(topic.into(), node);
                subscribing.await?
            }
            Some(TopicType::ReplyInbox) => {
                let subscribing = self
                    .streams
                    .subscribe::<Sealed<ContactRequestAccept>>(topic.into(), node);
                subscribing.await?
            }
            held => anyhow::bail!("{topic:?} is not an inbox we hold: {held:?}"),
        };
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
        let node = self.clone();
        let unsubscribe_from_mailbox = move |_| async move {
            let topic: p2panda::Topic = topic.into();
            error!(topic = ?topic.aliased(), "import failed; unsubscribing topic from mailbox so it can be re-imported on retry");
            if let Err(err) = node.mailboxes.unsubscribe(topic).await {
                error!(topic = ?topic.aliased(), ?err, "failed to unsubscribe topic after import failure");
            }
        };
        self.streams
            .import(topic.into(), stream, unsubscribe_from_mailbox)
            .await?;
        Ok(())
    }

    /// Process one received operation, resolve its `processed_tx` with the result, and acknowledge
    /// it if processing succeeded so that a failed operation is replayed another time.
    async fn process_operation<M: StreamBody>(
        &self,
        processed: ProcessedOperation<M>,
        source: Source,
        processed_tx: Option<ProcessedTx>,
    ) {
        let operation = TopicOperation::of(&processed);
        tracing::info!(op = ?operation.id().aliased(), topic = ?operation.topic().aliased(), "operation processing");

        let result = if self.recorded_for_app(&operation).await {
            self.process_app(&operation, processed.message(), &source)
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
            error!(?err, "process operation error");
            return;
        }

        if let Err(err) = self.ack_operation(&operation, &processed).await {
            error!(?err, "failed to acknowledge operation");
        }
    }

    /// As the push extension, record `operation` for the app to process too,
    /// unless the app acknowledged it already or authored it. Done before
    /// processing it, so the record outlives the extension being killed
    /// mid-way; returns whether to go on processing, since acknowledging an
    /// unrecorded operation would hide it from the app for good.
    async fn recorded_for_app(&self, operation: &TopicOperation) -> bool {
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

    async fn ack_operation<M>(
        &self,
        operation: &TopicOperation,
        processed: &ProcessedOperation<M>,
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
        processed.ack().await?;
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

    /// Enforce the tombstones of `root` and every edit of it.
    async fn enforce_tombstone_chain(
        &self,
        topic: TopicId,
        valid_ops: &ValidChatOps,
        root: Hash,
    ) -> anyhow::Result<()> {
        for hash in forward_edit_closure(valid_ops, root) {
            self.enforce_tombstone(topic, hash).await?;
        }
        Ok(())
    }

    /// Enforce the tombstone of every operation `reference` names in `topic`.
    async fn enforce_tombstones(
        &self,
        topic: TopicId,
        reference: &OpReference,
    ) -> anyhow::Result<()> {
        let hashes = self
            .projection
            .resolve_op_reference(topic, reference)
            .await?;
        for hash in hashes {
            self.enforce_tombstone(topic, hash).await?;
        }
        Ok(())
    }

    async fn warn_if_reply_invalid(
        &self,
        chat_id: ChatId,
        hash: Hash,
        reply: &OpReference,
    ) -> anyhow::Result<()> {
        let Some(target) = self.resolve_op_reference(chat_id, reply).await? else {
            warn!(op = ?hash.aliased(), "message replies to an unknown message");
            return Ok(());
        };
        let valid_ops = self.valid_chat_ops(chat_id).await?;
        let candidate = crate::chat::ReplyCandidate {
            target,
            self_hash: Some(hash),
        };
        if let Err(err) = candidate.validate(&valid_ops) {
            warn!(?err, op = ?hash.aliased(), "message carries an invalid reply annotation");
        }
        Ok(())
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
        let Some(m) = crate::topics::chat_message(&body.to_bytes()) else {
            return Ok(());
        };
        let author = operation.header.verifying_key;
        let log_id = operation.header.extensions.log_id();
        let topic = crate::topic::resolve_application_topic(&self.op_store.store, &author, &log_id)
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
        Ok(())
    }

    async fn process_app<M: StreamBody>(
        &self,
        operation: &TopicOperation,
        body: &M,
        source: &Source,
    ) -> anyhow::Result<()> {
        self.register_bootstrap(operation, source).await?;
        let Some(op) = self.topic_op(operation, body).await? else {
            tracing::info!(op = ?operation.id().aliased(), "operation is out of scope");
            return Ok(());
        };
        self.process_topic_op(operation, op).await
    }

    async fn process_topic_op(
        &self,
        operation: &TopicOperation,
        op: TopicOp,
    ) -> anyhow::Result<()> {
        let header = operation.processed().header();

        // If an operation is invalidated by the projection layer, we don't process it,
        // but still allow it to be acknowledged as processed.
        match self
            .projection
            .reduce(
                self.agent_id(),
                operation,
                &op,
                BadUseOfNode::from(self.clone()),
            )
            .await
        {
            // Continue processing.
            Ok(events) => {
                for event in events {
                    if let SystemNotification::DirectChatAccepted { peer, .. } = &event {
                        self.on_direct_chat_accepted(*peer).await?;
                    }
                    self.notify_system_event(event).await?;
                }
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
        }

        // A preaccept operation is processed as the chat operation it carries,
        // in the direct chat it was written for.
        let topic = match op.preaccept() {
            Some(op) => self.projection.current_chat_id(op.chat_id).await?.into(),
            None => operation.topic(),
        };

        // If a receiver is processing this, the tombstone may have been processed prior,
        // so we want to drop the payload now and not process it.
        if self.enforce_tombstone(topic, operation.id()).await? {
            // The payload is tombstoned, so we must not process it. Return early.
            self.notify_header(topic, header).await?;
            return Ok(());
        }

        let hash = operation.id();
        let author = DeviceId::from(operation.author());

        match &op {
            TopicOp::DirectChat(space, DirectChatAction::JoinGroup { chat_id, .. }) => {
                match self.projection.accepted_contact_in(*space).await? {
                    Some(invited_by) => self
                        .join_chat_group(&invited_by, *chat_id)
                        .await
                        .context("failed to join group from invitation")?,
                    None => warn!(
                        op = ?hash.aliased(),
                        "ignoring a group invitation in a direct chat that is not accepted"
                    ),
                }
            }

            TopicOp::CodeInbox(_, side, CodeInboxOp::ContactRequest(request)) => {
                if !self.process_contact_request(author, *side, request).await? {
                    return Ok(());
                }
            }

            TopicOp::ReplyInbox(_, side, accept) => {
                if !self.process_contact_accept(author, *side, accept).await? {
                    return Ok(());
                }
            }

            TopicOp::DeviceGroup(_, DeviceGroupAction::DeleteForMe(delete)) => {
                // Drop the payloads referenced by the delete.
                //
                // Unlike `DeleteForEveryone`, a `DeleteForMe` op is never shared with the
                // other chat participants, so their copies are untouched. We fall
                // through to `notify_payload` below so the frontend re-reads the
                // tombstone set and drops the message from its chat view.
                let chat_id = self
                    .projection
                    .chat_id_of_ref(self.device_id(), delete.chat)
                    .await?;
                let chat_topic: TopicId = chat_id.into();
                let valid_ops = self.valid_chat_ops(chat_id).await?;
                let roots = self
                    .projection
                    .resolve_op_reference(chat_topic, &delete.message)
                    .await?;
                for root in roots {
                    self.enforce_tombstone_chain(chat_topic, &valid_ops, root)
                        .await?;
                }
            }

            _ => {}
        }

        match op.chat_action() {
            Some(ChatAction::Message(m)) => {
                // Mirror the author-side reply validation, but only for
                // observability: an invalid reply annotation is ignored at
                // render time (the frontend applies the same rules), while the
                // message carrying it is still processed and shown.
                if let Some(reply) = m.reply() {
                    let chat_id = ChatId::from_topic_id(topic);
                    self.warn_if_reply_invalid(chat_id, hash, reply).await?;
                }

                // Nothing is fetched for someone whose request we have not
                // accepted; the copy they publish into the space afterwards
                // gets here again.
                let may_fetch = self
                    .projection
                    .may_fetch_attachments(self.device_id(), author, &op)
                    .await?;
                if let (Some(media), Some(blob_sync), true) =
                    (m.media(), &self.blob_sync, may_fetch)
                {
                    self.blob_decrypt_index.insert_blobs(topic.into(), media);
                    for item in media.iter() {
                        blob_sync
                            .add_to_fetch_pool(topic.into(), author, hash, item.hash())
                            .await?;
                    }
                }
            }

            Some(ChatAction::EditMessage { target, .. }) => {
                // Mirror the author-side validation: an edit that breaks the
                // linear-chain / authorship / window rules is ignored (not
                // forwarded to the frontend) with a warning.
                let chat_id = ChatId::from_topic_id(topic);
                let Some(target) = self.resolve_op_reference(chat_id, target).await? else {
                    warn!(op = ?hash.aliased(), "ignoring edit of an unknown message");
                    return Ok(());
                };
                let valid_ops = self.valid_chat_ops(chat_id).await?;
                let edit_ts: u64 = operation.processed().header().extensions.timestamp().into();
                let candidate = EditCandidate {
                    target,
                    editor: author,
                    timestamp: edit_ts,
                    self_hash: Some(hash),
                };
                if let Err(err) = candidate.validate(&valid_ops) {
                    warn!(?err, op = ?hash.aliased(), "ignoring invalid edit message");
                    return Ok(());
                }
            }

            Some(ChatAction::DeleteMessage { targets }) => {
                // Enforce the tombstones the projection just recorded, dropping
                // the targets' payloads. The delete op's *own* payload is only a
                // list of references (nothing sensitive), so we fall through to
                // `notify_payload` below: the frontend needs it to learn which
                // messages were deleted and render their placeholders.
                for target in targets {
                    self.enforce_tombstones(topic, target).await?;
                }
            }

            Some(ChatAction::Reaction(_)) | None => {}
        }

        // An ack never marks the topic dirty, or two online peers would ack
        // each other's acks forever.
        let in_chat_space = matches!(op, TopicOp::DirectChat(..) | TopicOp::GroupChat(..));
        let is_ack = matches!(
            op.accepted_chat_action(),
            Some(AcceptedChatAction::MessageAck { .. })
        );
        if in_chat_space && !is_ack && author != self.device_id() {
            self.mark_ack_topic_dirty(ChatId::from_topic_id(topic));
        }

        // An operation written in a preaccept log may need replaying.
        let replay_peer = match op.preaccept() {
            Some(op) => Some(op.peer),
            None => self.replayed_message_author(topic, author).await?,
        };
        if let Some(peer) = replay_peer {
            self.spawn_preaccept_replay(peer);
        }

        tracing::debug!(hash = ?hash.aliased(), "processed operation");

        // For all message types except groups control messages notify that a new payload has been
        // received.

        // @TODO: the application layer is informed of all events here even if something in the
        // processing resulted in an error. It might be required that the frontend is also
        // informed of any errors or these events are not even forwarded.

        self.notify_payload(topic, &operation.processed().header(), &op.payload())
            .await?;

        Ok(())
    }

    /// What follows from a contact request the projection took in. Returns
    /// whether the frontend is to be told of it.
    async fn process_contact_request(
        &self,
        author: DeviceId,
        side: CodeInboxSide,
        request: &ContactRequestOp,
    ) -> anyhow::Result<bool> {
        let from_someone_else = author != self.device_id();
        match side {
            // Another scanner's request on a shared code inbox we only
            // synced as an intermediary is not for us.
            CodeInboxSide::Theirs { .. } if from_someone_else => return Ok(false),
            CodeInboxSide::Theirs { .. } => {}
            // A request arrived on our code inbox. Perform no network
            // side-effects (bootstrap registration) and disclose nothing
            // about us until the user explicitly accepts (see
            // `accept_contact`). This keeps an unsolicited request, e.g.
            // anyone scanning a shared QR, from amplifying our resources or
            // handing our profile to every scanner.
            CodeInboxSide::Mine if from_someone_else => {
                self.save_keybundle(request.request.keybundle.clone())
                    .await?;
            }
            CodeInboxSide::Mine => {}
        }
        // Mutual add: each of us requested the other in time. Neither
        // request accepts the other by itself. One of us two answers the
        // other's with a `ContactRequestAccept` without waiting for a manual
        // tap, which creates the space, and that message is what accepts the
        // chat, on both sides. Whichever of the two requests we process
        // second gets us here. A read-only node (the push extension) leaves
        // this to the app.
        self.answer_crossed_requests_with(request.peer).await?;
        Ok(true)
    }

    /// What follows from the acceptance of a contact request the projection
    /// took in. Returns whether the frontend is to be told of it.
    async fn process_contact_accept(
        &self,
        author: DeviceId,
        side: ReplyInboxSide,
        accept: &ContactAcceptOp,
    ) -> anyhow::Result<bool> {
        if author == self.device_id() {
            return Ok(true);
        }
        // The op must arrive on our own reply inbox and be signed by the
        // device whose QR we scanned, so that a third party can't inject a
        // spoofed acceptance.
        let ReplyInboxSide::Mine { code_owner } = side else {
            return Ok(false);
        };
        if code_owner != author {
            tracing::warn!(
                ?author,
                expected = ?code_owner,
                "ContactRequestAccept author does not match expected; ignoring"
            );
            return Ok(false);
        }
        self.save_keybundle(accept.accept.keybundle.clone()).await?;
        Ok(true)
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

    /// The peer who wrote an operation in our direct chat with them, if
    /// `topic` is one. It may be the last of their replayed preaccept
    /// messages that we were waiting for.
    async fn replayed_message_author(
        &self,
        topic: TopicId,
        author: DeviceId,
    ) -> anyhow::Result<Option<DeviceId>> {
        if author == self.device_id() {
            return Ok(None);
        }
        let peer = self
            .projection
            .direct_chat_peer(ChatId::from_topic_id(topic))
            .await?;
        Ok(peer.filter(|peer| *peer == author))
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

impl<M: StreamBody> Processor<M> for Node {
    async fn process(
        &self,
        operation: ProcessedOperation<M>,
        source: Source,
        processed_tx: Option<ProcessedTx>,
    ) {
        let _processing = self.processing.lock().await;
        // A stalled processor stalls p2panda's bounded pipeline, so this
        // is the only early warning that it has fallen behind.
        warn_if_slow(
            "processing an operation",
            self.process_operation(operation, source, processed_tx),
        )
        .await;
    }

    async fn space_members_changed(&self, topic: p2panda::Topic) {
        let _processing = self.processing.lock().await;
        if let Err(err) = self.notify_group_members_changed(topic).await {
            warn!(topic = ?topic.aliased(), ?err, "failed to announce a membership change");
        }
        self.spawn_missing_profile_push(ChatId::from_topic_id(topic.into()));
    }

    fn group_membership_op(&self, topic: p2panda::Topic, header: Header) {
        let topic = topic.into();
        self.notify(SystemNotification::Membership { topic, header }.into());
    }
}
