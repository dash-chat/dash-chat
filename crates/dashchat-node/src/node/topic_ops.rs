use p2panda::streams::ProcessedOperation;

use crate::stores::{CodeInboxSide, HeldTopic, ReplyInboxSide};
use crate::topic::contact_requests_log_id;
use crate::{CodeInboxOp, ContactAcceptOp, ContactRequestOp, TopicOp};

use super::*;

impl Node {
    /// Read an operation as what the type of its topic and its log let it
    /// be. `None` for anything else, which is dropped.
    pub(super) async fn topic_op(
        &self,
        operation: &ProcessedOperation<Payload>,
    ) -> anyhow::Result<Option<TopicOp>> {
        let topic = operation.topic();
        let author = DeviceId::from(operation.author());
        let Some(held) = self.local_store.held_topic(topic).await? else {
            return Ok(None);
        };
        Ok(match (held, operation.message()) {
            (HeldTopic::DirectChat(chat), Payload::Chat(payload)) => {
                let fits = !matches!(
                    payload,
                    ChatPayload::GroupInfo(_) | ChatPayload::IntroduceAgents { .. }
                );
                fits.then(|| TopicOp::DirectChat(chat, payload.clone()))
            }
            (HeldTopic::GroupChat(chat), Payload::Chat(payload)) => {
                let fits = !matches!(payload, ChatPayload::JoinGroup { .. });
                fits.then(|| TopicOp::GroupChat(chat, payload.clone()))
            }
            (HeldTopic::DeviceGroup(group), Payload::DeviceGroup(payload)) => self
                .is_device_group_member(topic, author)
                .await?
                .then(|| TopicOp::DeviceGroup(group, payload.clone())),
            (HeldTopic::CodeInbox(inbox, side), Payload::Inbox(sealed)) => self
                .code_inbox_op(operation, side, sealed)
                .await?
                .map(|op| TopicOp::CodeInbox(inbox, side, op)),
            (HeldTopic::ReplyInbox(inbox, side), Payload::Inbox(sealed)) => self
                .contact_accept_op(operation, side, sealed)?
                .map(|op| TopicOp::ReplyInbox(inbox, side, op)),
            _ => None,
        })
    }

    /// Only my own devices write to my device group, and the space's
    /// membership is the authority on which devices are mine. An op from a
    /// non-member must never affect my state.
    async fn is_device_group_member(
        &self,
        device_group: TopicId,
        author: DeviceId,
    ) -> anyhow::Result<bool> {
        let members = self.space_members(device_group).await?;
        Ok(members.iter().any(|(member, _)| *member == author))
    }

    /// A code inbox message is read only in the log of its kind, and only if
    /// this device wrote it or can open it.
    async fn code_inbox_op(
        &self,
        operation: &ProcessedOperation<Payload>,
        side: CodeInboxSide,
        sealed: &Sealed<InboxPlaintext>,
    ) -> anyhow::Result<Option<CodeInboxOp>> {
        let topic = operation.topic();
        let author = DeviceId::from(operation.author());
        let log_id = operation.processed().header().extensions.log_id();
        if log_id != contact_requests_log_id(topic) {
            let preaccept = self
                .open_preaccept(topic, author, log_id.into(), sealed)
                .await?;
            return Ok(preaccept.map(CodeInboxOp::Preaccept));
        }
        let ours = author == self.device_id();
        if matches!(side, CodeInboxSide::Theirs { .. }) && !ours {
            return Ok(None);
        }
        let Ok(InboxPlaintext::ContactRequest {
            profile,
            keybundle,
            agent_id,
            reply_topic,
            expires_at,
        }) = self.open_sealed_payload(topic, author, sealed)
        else {
            return Ok(None);
        };
        Ok(Some(CodeInboxOp::ContactRequest(ContactRequestOp {
            peer: self.sealed_peer(topic, author, sealed)?,
            profile,
            keybundle,
            agent_id,
            reply_topic,
            expires_at,
        })))
    }

    /// An acceptance is read only in the contact requests log of a reply
    /// inbox, written by whoever that inbox expects it from.
    fn contact_accept_op(
        &self,
        operation: &ProcessedOperation<Payload>,
        side: ReplyInboxSide,
        sealed: &Sealed<InboxPlaintext>,
    ) -> anyhow::Result<Option<ContactAcceptOp>> {
        let topic = operation.topic();
        let author = DeviceId::from(operation.author());
        let log_id = operation.processed().header().extensions.log_id();
        if log_id != contact_requests_log_id(topic) {
            return Ok(None);
        }
        let expected_author = match side {
            ReplyInboxSide::Mine { code_owner } => code_owner,
            ReplyInboxSide::Theirs { .. } => self.device_id(),
        };
        if author != expected_author {
            return Ok(None);
        }
        let Ok(InboxPlaintext::ContactRequestAccept {
            profile,
            keybundle,
            agent_id,
            direct_chat_id,
        }) = self.open_sealed_payload(topic, author, sealed)
        else {
            return Ok(None);
        };
        Ok(Some(ContactAcceptOp {
            peer: self.sealed_peer(topic, author, sealed)?,
            profile,
            keybundle,
            agent_id,
            direct_chat_id,
        }))
    }
}
