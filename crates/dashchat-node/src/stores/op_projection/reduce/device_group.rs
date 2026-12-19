use crate::TopicOperation;

use super::super::messages::TombstoneReason;
use super::super::{EngineCommand, ProjectionError, Scope, operation_timestamp};
use crate::{AgentId, DeviceGroupPayload, DeviceId, SystemNotification};

impl Scope {
    pub(super) async fn reduce_device_group(
        &self,
        me: AgentId,
        my_device: DeviceId,
        author: DeviceId,
        payload: &DeviceGroupPayload,
        operation: &TopicOperation,
    ) -> Result<Option<SystemNotification>, ProjectionError> {
        Ok(match payload {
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
                self.record_added_contact(*agent_id, *direct_chat_topic_id)
                    .await?;
                self.register_contact_direct_chat(*device_pubkey, *direct_chat_topic_id)
                    .await?;
                None
            }
            DeviceGroupPayload::PendingContactRequest(request) => {
                self.register_contact_request(my_device, author, request.device_pubkey)
                    .await?;
                self.record_outgoing_contact_request(request, operation_timestamp(operation))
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
                    .tombstone_message_for_me(delete.chat, chat_id, &delete.message)
                    .await?;
                self.hide_message(delete.chat, &delete.message).await?;
                self.remove_media(&hashes).await?;
                self.command(EngineCommand::DropBodies {
                    topic: chat_id.into(),
                    hashes: hashes.clone(),
                });
                Some(SystemNotification::Tombstones {
                    chat: delete.chat,
                    hashes,
                    reason: TombstoneReason::DeletedForMe,
                })
            }
            DeviceGroupPayload::ReadMessages(read) => {
                self.mark_read(read.chat, &read.messages).await?;
                None
            }
            _ => None,
        })
    }
}
