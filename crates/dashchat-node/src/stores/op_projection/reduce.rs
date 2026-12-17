use super::messages::TombstoneReason;
use aliased::Aliasing;
use p2panda::streams::ProcessedOperation;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use super::{BadUseOfNode, OpProjection, ProjectionError, operation_timestamp};
use crate::{
    AgentId, ChatId, ChatPayload, DeviceGroupPayload, DeviceId, InboxPlaintext, Payload, Profile,
    SystemNotification, TopicId,
};

impl OpProjection {
    pub async fn reduce(
        &self,
        me: AgentId,
        my_device: DeviceId,
        operation: &ProcessedOperation<Payload>,
        // XXX: once refined operation logs (e.g. `all_valid_ops`) are moved
        //      to the projection layer, this Node injection must be removed.
        node: BadUseOfNode,
    ) -> Result<Vec<SystemNotification>, ProjectionError> {
        let author = DeviceId::from(operation.author());
        // A preaccept operation is reduced as the chat operation it carries,
        // in the direct chat it was written for. It names that chat by a
        // placeholder id, which the chat no longer goes by once it has a space.
        let preaccept = node.preaccept_op(operation).await?;
        let preaccept_payload = preaccept
            .as_ref()
            .map(|op| Payload::Chat(op.payload.clone()));
        let payload = preaccept_payload.as_ref().unwrap_or(operation.message());
        self.enforce_blocklist(author, payload).await?;
        Self::enforce_lamport_bound(payload)?;
        let topic = match &preaccept {
            Some(op) => {
                self.claim_preaccept_chat(my_device, operation.topic(), author, op)
                    .await?;
                self.current_chat_id(op.chat_id).await?.into()
            }
            None => operation.topic(),
        };

        let plaintext = match &preaccept {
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

        let event = match &payload {
            Payload::Chat(ChatPayload::MessageAck { acks }) => {
                let mut delivered = BTreeMap::new();
                for (acked_author, acked) in acks {
                    self.record_message_ack(topic, author, *acked_author, acked)
                        .await?;
                    // Announced even when the store already held it; only an ack
                    // behind the recorded one is skipped.
                    let current = self
                        .recorded_message_ack(topic, author, *acked_author)
                        .await?
                        == Some(acked.seq);
                    if current && self.ack_counts_as_delivered(author, *acked_author).await? {
                        delivered.insert(*acked_author, acked.clone());
                    }
                }
                let chat = self.chat_ref(ChatId::from_topic_id(topic)).await?;
                (!delivered.is_empty()).then_some(SystemNotification::MessageAcks {
                    chat,
                    acks: delivered,
                })
            }

            // Only group chat creation publishes this (`Node::create_chat_group`),
            // so it is what defines a topic as a group chat in the projection.
            Payload::Chat(ChatPayload::IntroduceAgents { agents }) => {
                let chat_id = ChatId::from_topic_id(topic);
                self.mark_group_as_group_chat(chat_id).await?;
                // Announced even when the group was already marked: the iOS push
                // extension marks it in the shared store first, and the app's
                // frontend still has to hear about it.
                events.push(SystemNotification::GroupChatAdded { chat_id });
                for (device_id, agent_id) in agents {
                    self.save_agent_mapping(*device_id, *agent_id).await?;
                }
                Some(SystemNotification::AgentsIntroduced {
                    agents: agents.clone(),
                })
            }

            Payload::Chat(ChatPayload::DeleteMessage { targets }) => {
                let (canonical, copies) = self.resolve_delete_targets(topic, targets).await?;
                let header = operation.processed().header();
                if self
                    .validate_delete(topic, &header, &canonical, node)
                    .await?
                {
                    for target in targets {
                        self.add_reference_tombstone(target, TombstoneReason::DeletedForEveryone)
                            .await?;
                    }
                    Some(SystemNotification::Tombstones {
                        chat: self.chat_ref(ChatId::from_topic_id(topic.into())).await?,
                        hashes: copies,
                        reason: TombstoneReason::DeletedForEveryone,
                    })
                } else {
                    None
                }
            }

            Payload::Chat(ChatPayload::EditMessage { target, .. }) => {
                // An edit of an already-tombstoned message is itself tombstoned,
                // inheriting the referent's reason. This is how a delete-for-me
                // (which only names the original message) reaches edits that
                // arrive after the delete, and it keeps a delete-for-everyone's
                // late edits from lingering too. Edits of live messages are
                // validated later in `process_app`.
                if let Some((edit_hash, reason)) = self.tombstoned_copy(topic, target).await? {
                    let self_hash = operation.processed().header().hash();
                    self.add_tombstone(topic.into(), self_hash, reason).await?;
                    Some(SystemNotification::Tombstones {
                        chat: self.chat_ref(ChatId::from_topic_id(topic.into())).await?,
                        hashes: BTreeSet::from_iter([edit_hash]),
                        reason,
                    })
                } else {
                    None
                }
            }

            Payload::Chat(ChatPayload::SetProfile(profile)) => {
                self.reduce_profile(author, profile, operation).await?
            }

            Payload::DeviceGroup(p) => {
                // Only my own devices write to my device group, and the device
                // group space's membership is the authority on which devices are
                // mine. An op on any other topic (e.g. a chat space, whose
                // members are not my devices) or from a non-member must never
                // affect my state, above all not map its author onto my agent.
                let device_group_topic: TopicId = node.device_group_topic().into();
                if topic != device_group_topic {
                    return Err(ProjectionError::invalid(format!(
                        "device group payload on non-device-group topic {:?}",
                        topic.aliased()
                    )));
                }
                let is_member = node
                    .space_members(topic)
                    .await?
                    .iter()
                    .any(|(member, _)| *member == author);
                if !is_member {
                    return Err(ProjectionError::invalid(format!(
                        "device group op authored by non-member {:?}",
                        author.aliased()
                    )));
                }
                match p {
                    DeviceGroupPayload::SetProfile(profile) => {
                        self.save_agent_mapping(author, me).await?;
                        self.reduce_profile(author, profile, operation).await?
                    }
                    DeviceGroupPayload::AddContact {
                        agent_id,
                        direct_chat_topic_id,
                        device_pubkey,
                    } => {
                        self.ensure_agent(*agent_id).await?;
                        self.register_contact_direct_chat(*device_pubkey, *direct_chat_topic_id)
                            .await?;
                        None
                    }
                    DeviceGroupPayload::PendingContactRequest(request) => {
                        self.register_contact_request(my_device, author, request.device_pubkey)
                            .await?;
                        None
                    }
                    DeviceGroupPayload::BlockAgent(agent_id) => {
                        self.block_agent(*agent_id).await?;
                        None
                    }
                    DeviceGroupPayload::UnblockAgent(agent_id) => {
                        self.unblock_agent(*agent_id).await?;
                        None
                    }
                    DeviceGroupPayload::DeleteForMe(delete) => {
                        let chat_id = self.chat_id_of_ref(my_device, delete.chat).await?;
                        let hashes = self
                            .tombstone_message_for_me(chat_id, &delete.message, node)
                            .await?;
                        Some(SystemNotification::Tombstones {
                            chat: delete.chat,
                            hashes,
                            reason: TombstoneReason::DeletedForMe,
                        })
                    }
                    _ => None,
                }
            }

            // ACID: TODO: it's not correct to unconditionally save contact info here.
            //             This needs to be limited to only accepted requests.
            Payload::Inbox(sealed) => match node.0.open_sealed_payload(topic, author, sealed) {
                Ok(InboxPlaintext::ContactRequest {
                    agent_id,
                    profile,
                    expires_at,
                    reply_topic,
                    ..
                }) => {
                    Self::enforce_contact_requests_log(operation)?;
                    let me = my_device;
                    let peer = node.0.sealed_peer(topic, author, sealed)?;
                    let recipient = if author == me { peer } else { me };
                    self.register_contact_request(me, author, recipient).await?;
                    let requested_at = operation_timestamp(operation);
                    self.record_contact_request(
                        peer,
                        author,
                        requested_at,
                        expires_at,
                        reply_topic.into(),
                    )
                    .await?;
                    Some(
                        self.introduce_agent(author, agent_id, &profile, operation)
                            .await?,
                    )
                }
                Ok(InboxPlaintext::ContactRequestAccept {
                    agent_id,
                    profile,
                    direct_chat_id,
                    ..
                }) => {
                    Self::enforce_contact_requests_log(operation)?;
                    let me = my_device;
                    let peer = node.0.sealed_peer(topic, author, sealed)?;
                    let requester = if author == me { peer } else { me };
                    if self
                        .request_is_answered_on(me, peer, requester, topic)
                        .await?
                        && self.can_be_direct_chat_with(peer, direct_chat_id).await?
                    {
                        events.push(self.accept_direct_chat(peer, direct_chat_id).await?);
                    } else {
                        tracing::warn!(
                            op = ?operation.id().aliased(),
                            peer = ?peer.aliased(),
                            "ignoring an acceptance: it answers no standing request, or names a chat in use"
                        );
                    }
                    Some(
                        self.introduce_agent(author, agent_id, &profile, operation)
                            .await?,
                    )
                }
                // One that reaches here sits outside its preaccept log.
                Ok(InboxPlaintext::Preaccept { .. }) | Err(_) => None,
            },

            _ => {
                // Nothing to do.
                None
            }
        };

        if let Payload::Chat(chat_payload) = &payload {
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

    // === helpers === //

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
        payload: &Payload,
    ) -> Result<(), ProjectionError> {
        if self.is_author_blocked(&author).await? {
            let allow = match payload {
                // Group info messages are necessary to maintain group chats.
                Payload::Chat(ChatPayload::GroupInfo(_)) => true,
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
