use std::collections::{BTreeMap, BTreeSet};

use crate::TopicOperation;

use super::super::messages::TombstoneReason;
use super::super::{EngineCommand, ProjectionError, Scope, operation_timestamp};
use crate::stores::{DirectChatId, GroupChatId};
use crate::{ChatId, ChatPayload, DeviceId, SystemNotification, TopicId};

impl Scope {
    pub(super) async fn reduce_direct_chat(
        &self,
        chat: DirectChatId,
        author: DeviceId,
        operation: &TopicOperation,
        payload: &ChatPayload,
    ) -> Result<Option<SystemNotification>, ProjectionError> {
        self.reduce_chat((*chat).into(), author, operation, payload)
            .await
    }

    pub(super) async fn reduce_group_chat(
        &self,
        chat: GroupChatId,
        author: DeviceId,
        operation: &TopicOperation,
        payload: &ChatPayload,
    ) -> Result<Option<SystemNotification>, ProjectionError> {
        self.reduce_chat((*chat).into(), author, operation, payload)
            .await
    }

    /// What a direct chat and a group chat have in common. A preaccept
    /// message is reduced here too, as the chat operation it carries.
    pub(super) async fn reduce_chat(
        &self,
        topic: TopicId,
        author: DeviceId,
        operation: &TopicOperation,
        payload: &ChatPayload,
    ) -> Result<Option<SystemNotification>, ProjectionError> {
        Ok(match payload {
            ChatPayload::MessageAck { acks } => {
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

            ChatPayload::DeleteMessage { targets } => {
                let (_, copies) = self.resolve_delete_targets(topic, targets).await?;
                let chat = self.chat_ref(ChatId::from_topic_id(topic)).await?;
                let anything_left = self
                    .check_delete(chat, author, operation_timestamp(operation), targets)
                    .await?
                    .map_err(|err| {
                        ProjectionError::invalid(format!("invalid delete message: {err}"))
                    })?;
                self.remove_media(&copies).await?;
                self.command(EngineCommand::DropBodies {
                    topic,
                    hashes: copies.clone(),
                });
                if anything_left {
                    for target in targets {
                        self.add_reference_tombstone(target, TombstoneReason::DeletedForEveryone)
                            .await?;
                        self.clear_message(chat, target).await?;
                        self.remove_edit(chat, target).await?;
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

            ChatPayload::EditMessage { target, .. } => {
                // An edit of an already-tombstoned message is itself tombstoned,
                // inheriting the referent's reason. This is how a delete-for-me
                // (which only names the original message) reaches edits that
                // arrive after the delete, and it keeps a delete-for-everyone's
                // late edits from lingering too. Edits of live messages are
                // validated later in `process_app`.
                if let Some((edit_hash, reason)) = self.tombstoned_copy(topic, target).await? {
                    let self_hash = operation.header().hash();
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

            ChatPayload::Reaction(reaction) => {
                let chat = self.chat_ref(ChatId::from_topic_id(topic)).await?;
                self.set_reaction(
                    chat,
                    &reaction.target,
                    author,
                    operation_timestamp(operation),
                    reaction.emoji.clone().into_inner(),
                )
                .await?;
                None
            }

            ChatPayload::JoinGroup { chat_id, .. } => {
                self.mark_group_as_group_chat(*chat_id).await?;
                self.command(EngineCommand::JoinSpace {
                    topic: (*chat_id).into(),
                    space: crate::SpaceType::GroupChat,
                });
                Some(SystemNotification::GroupChatAdded { chat_id: *chat_id })
            }

            ChatPayload::SetProfile(profile) => {
                if operation.topic() == topic {
                    self.record_profile_in(topic, author).await?;
                }
                self.reduce_profile(author, profile, operation).await?
            }

            ChatPayload::GroupInfo(info) => {
                self.record_group_info(
                    topic,
                    info,
                    operation_timestamp(operation),
                    operation.header().seq_num,
                )
                .await?;
                None
            }

            _ => None,
        })
    }
}
