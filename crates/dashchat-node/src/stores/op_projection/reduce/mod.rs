//! One reducer per topic type. [`OpProjection::reduce`] does what every
//! operation needs and hands the operation to the reducer of its topic.

mod chat;
mod code_inbox;
mod device_group;
mod reply_inbox;

use p2panda::streams::ProcessedOperation;

use super::chat_message_edits::EditOp;
use super::{
    EngineCommand, OpProjection, Outcome, ProjectionError, Reduced, Scope, operation_timestamp,
};
use crate::{
    AgentId, ChatId, ChatPayload, DeviceGroupPayload, DeviceId, Payload, Profile,
    SystemNotification, TopicOp,
};

impl Scope {
    pub async fn reduce(
        &self,
        me: AgentId,
        my_device: DeviceId,
        operation: &ProcessedOperation<Payload>,
        topic_op: &TopicOp,
        // The body as its author wrote it, when the operation is not a
        // preaccept one, which carries its own.
        plaintext: Option<Vec<u8>>,
    ) -> Result<Reduced, ProjectionError> {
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
            None => plaintext,
        };
        let mut events = Vec::new();
        let mut reference = None;
        if let Some(plaintext) = plaintext {
            reference = Some(
                self.record_op_reference(topic, operation, &plaintext, preaccept.is_some())
                    .await?,
            );
            events.extend(self.tombstone_notice(topic, operation.id()).await?);
        }

        let event = match topic_op {
            TopicOp::DirectChat(chat, payload) => {
                self.reduce_direct_chat(*chat, author, operation, payload)
                    .await?
            }
            TopicOp::GroupChat(chat, payload) => {
                self.reduce_group_chat(*chat, author, operation, payload, &mut events)
                    .await?
            }
            TopicOp::DeviceGroup(_, payload) => {
                self.reduce_device_group(me, my_device, author, payload, operation)
                    .await?
            }
            TopicOp::CodeInbox(_, side, op) => {
                self.reduce_code_inbox(my_device, topic, side, author, operation, op)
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

        let mut outcome = Outcome::Applied;
        if self.is_tombstoned(topic, operation.id()).await? {
            outcome = Outcome::Tombstoned;
            self.command(EngineCommand::EnforceTombstones {
                topic,
                hashes: [operation.id()].into(),
            });
        }
        let tombstoned = outcome == Outcome::Tombstoned;

        if let Some(chat_payload) = chat_payload {
            let chat_id = ChatId::from_topic_id(topic);
            if let ChatPayload::Message(message) = chat_payload {
                self.record_chat_lamport(topic, message.lamport).await?;
                // Nothing is fetched for someone whose request we have not
                // accepted; the copy they publish into the space afterwards
                // gets here again.
                let from_stranger = preaccept.is_some() && author != my_device;
                if let Some(reference) = &reference {
                    let chat = self.chat_ref(chat_id).await?;
                    // A message deleted before it got here still takes its
                    // place, without its content.
                    let deleted = self.tombstone_reason(topic, operation.id()).await?;
                    self.add_message(
                        chat,
                        reference,
                        operation.id(),
                        author,
                        operation_timestamp(operation),
                        message,
                        deleted,
                    )
                    .await?;
                    if preaccept.is_none() {
                        let seq_num = operation.processed().header().seq_num;
                        self.place_message(chat, reference, topic, seq_num).await?;
                    }
                }
                if let Some(media) = message.media()
                    && !from_stranger
                    && !tombstoned
                {
                    self.command(EngineCommand::FetchMedia {
                        topic,
                        author,
                        op: operation.id(),
                        media: media.clone(),
                    });
                }
            }
            if let (ChatPayload::EditMessage { message, target }, Some(reference)) =
                (chat_payload, &reference)
                && !tombstoned
            {
                let chat = self.chat_ref(chat_id).await?;
                let edit = EditOp {
                    reference,
                    target,
                    hash: operation.id(),
                    editor: author,
                    timestamp: operation_timestamp(operation),
                    text: message.clone().into_inner(),
                };
                if !self.add_edit(chat, edit).await? {
                    outcome = Outcome::IgnoredEdit;
                }
            }
            // An ack names a position in the chat's own log, which a
            // preaccept operation only takes once it is republished there.
            if !matches!(chat_payload, ChatPayload::MessageAck { .. }) && preaccept.is_none() {
                let header = &operation.processed().header();
                self.record_chat_log_head(topic, author, header.seq_num, header.hash())
                    .await?;
                // An ack is never acknowledged, or two online peers would
                // acknowledge each other's acks forever.
                if outcome == Outcome::Applied && author != my_device {
                    self.command(EngineCommand::MarkAckDirty { chat: chat_id });
                }
            }
        }

        if outcome == Outcome::Applied {
            // An operation written in a preaccept log may need replaying, and
            // one the peer wrote in our direct chat may be the last of theirs
            // that we were waiting for.
            let replay_peer = match preaccept {
                Some(op) => Some(op.peer),
                None if author == my_device => None,
                None => self
                    .direct_chat_peer(ChatId::from_topic_id(topic))
                    .await?
                    .filter(|peer| *peer == author),
            };
            if let Some(peer) = replay_peer {
                self.command(EngineCommand::ReplayPreaccept { peer });
            }
        }

        let changed_chat = match topic_op {
            TopicOp::DeviceGroup(_, DeviceGroupPayload::DeleteForMe(delete)) => Some(delete.chat),
            TopicOp::DeviceGroup(_, DeviceGroupPayload::ReadMessages(read)) => Some(read.chat),
            _ if chat_payload.is_some() => Some(self.chat_ref(ChatId::from_topic_id(topic)).await?),
            _ => None,
        };

        events.extend(event);
        Ok(Reduced {
            events,
            outcome,
            changed_chat,
        })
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
