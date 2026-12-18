//! One reducer per topic type. [`OpProjection::reduce`] does what every
//! operation needs and hands the operation to the reducer of its topic.

mod chat;
mod code_inbox;
mod device_group;
mod reply_inbox;

use p2panda::streams::ProcessedOperation;

use super::{BadUseOfNode, OpProjection, ProjectionError, Scope, operation_timestamp};
use crate::{AgentId, ChatPayload, DeviceId, Payload, Profile, SystemNotification, TopicOp};

impl Scope {
    pub async fn reduce(
        &self,
        me: AgentId,
        my_device: DeviceId,
        operation: &ProcessedOperation<Payload>,
        topic_op: &TopicOp,
        // XXX: once refined operation logs (e.g. `all_valid_ops`) are moved
        //      to the projection layer, this Node injection must be removed.
        node: BadUseOfNode,
    ) -> Result<Vec<SystemNotification>, ProjectionError> {
        let author = DeviceId::from(operation.author());
        // A preaccept operation is reduced as the chat operation it carries,
        // in the direct chat it was written for. It names that chat by a
        // placeholder id, which the chat no longer goes by once it has a space.
        let preaccept = topic_op.preaccept();
        let chat_payload = topic_op.chat_payload();
        self.enforce_blocklist(author, topic_op).await?;
        OpProjection::enforce_lamport_bound(chat_payload)?;
        let topic = match preaccept {
            Some(op) => {
                self.claim_preaccept_chat(my_device, operation.topic(), author, op)
                    .await?;
                self.current_chat_id(op.chat_id).await?.into()
            }
            None => operation.topic(),
        };

        let plaintext = match preaccept {
            Some(op) => Some(op.plaintext.clone()),
            None => node
                .op_store
                .plaintext(operation.processed().operation.clone())
                .await?
                .map(|body| body.to_bytes()),
        };
        let mut events = Vec::new();
        if let Some(plaintext) = plaintext {
            self.record_op_reference(topic, operation, &plaintext, preaccept.is_some())
                .await?;
            events.extend(self.tombstone_notice(topic, operation.id()).await?);
        }

        let event = match topic_op {
            TopicOp::DirectChat(chat, payload) => {
                self.reduce_direct_chat(*chat, author, operation, payload, node)
                    .await?
            }
            TopicOp::GroupChat(chat, payload) => {
                self.reduce_group_chat(*chat, author, operation, payload, &mut events, node)
                    .await?
            }
            TopicOp::DeviceGroup(_, payload) => {
                self.reduce_device_group(me, my_device, author, payload, operation, node)
                    .await?
            }
            TopicOp::CodeInbox(_, side, op) => {
                self.reduce_code_inbox(my_device, topic, side, author, operation, op, node)
                    .await?
            }
            TopicOp::ReplyInbox(inbox, side, accept) => {
                self.reduce_reply_inbox(
                    my_device,
                    *inbox,
                    side,
                    author,
                    operation,
                    accept,
                    &mut events,
                )
                .await?
            }
        };

        if let Some(chat_payload) = chat_payload {
            if let ChatPayload::Message(message) = chat_payload {
                self.record_chat_lamport(topic, message.lamport).await?;
            }
            // An ack names a position in the chat's own log, which a
            // preaccept operation only takes once it is republished there.
            if !matches!(chat_payload, ChatPayload::MessageAck { .. }) && preaccept.is_none() {
                let header = &operation.processed().header();
                self.record_chat_log_head(topic, author, header.seq_num, header.hash())
                    .await?;
            }
        }

        events.extend(event);
        Ok(events)
    }
}

impl OpProjection {
    /// Record a profile `author` published, notifying when it is newer than
    /// the one held for that device.
    pub(super) async fn reduce_profile(
        &self,
        author: DeviceId,
        profile: &Profile,
        operation: &ProcessedOperation<Payload>,
    ) -> anyhow::Result<Option<SystemNotification>> {
        let changed = self
            .save_profile(author, profile.clone(), operation_timestamp(operation))
            .await?;
        if !changed {
            return Ok(None);
        }
        Ok(Some(SystemNotification::ProfileChanged {
            device_id: author,
            agent_id: self.lookup_contact_by_device_id(author).await?,
        }))
    }

    /// While the contact is blocked, invalidate all operations from them except for the necessary ones.
    pub(super) async fn enforce_blocklist(
        &self,
        author: DeviceId,
        topic_op: &TopicOp,
    ) -> Result<(), ProjectionError> {
        if self.is_author_blocked(&author).await? {
            let allow = match topic_op {
                // Group info messages are necessary to maintain group chats.
                TopicOp::GroupChat(_, ChatPayload::GroupInfo(_)) => true,
                // All other operations are invalid.
                _ => false,
            };
            if !allow {
                return Err(ProjectionError::invalid(format!(
                    "author {author} is blocked"
                )));
            }
        };
        Ok(())
    }
}
