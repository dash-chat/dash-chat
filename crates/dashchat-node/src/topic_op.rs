//! An operation read as what its topic type and its log let it be.
//! `Node::topic_op` is the only place that builds one, so whatever handles a
//! [`TopicOp`] never meets a body outside the topic and log it was written in.

use crate::stores::{
    CodeInboxId, CodeInboxSide, DirectChatId, GroupChatId, ReplyInboxId, ReplyInboxSide,
};
use crate::{
    AcceptedChatAction, ChatAction, ChatId, CodeInboxEntry, ContactRequest, ContactRequestAccept,
    DeviceGroupAction, DeviceGroupId, DeviceId, DirectChatAction, GroupChatAction, InboxBody,
    Payload, Sealed,
};

pub enum TopicOp {
    DirectChat(DirectChatId, DirectChatAction),
    GroupChat(GroupChatId, GroupChatAction),
    DeviceGroup(DeviceGroupId, DeviceGroupAction),
    CodeInbox(CodeInboxId, CodeInboxSide, CodeInboxOp),
    ReplyInbox(ReplyInboxId, ReplyInboxSide, ContactAcceptOp),
}

/// A code inbox entry that this device wrote or can open.
pub enum CodeInboxOp {
    ContactRequest(ContactRequestOp),
    Preaccept(PreacceptOp),
}

pub struct ContactRequestOp {
    /// The other party of the exchange.
    pub peer: DeviceId,
    pub sealed: Sealed<ContactRequest>,
    pub request: ContactRequest,
}

/// The acceptance of a contact request, on a reply inbox, that this device
/// wrote or can open.
pub struct ContactAcceptOp {
    /// The other party of the exchange.
    pub peer: DeviceId,
    pub sealed: Sealed<ContactRequestAccept>,
    pub accept: ContactRequestAccept,
}

/// A chat operation read from a preaccept log.
pub struct PreacceptOp {
    /// The id the direct chat goes by until its request is accepted.
    pub chat_id: ChatId,
    /// The other party of the direct chat.
    pub peer: DeviceId,
    pub action: ChatAction,
}

impl TopicOp {
    pub fn accepted_chat_action(&self) -> Option<&AcceptedChatAction> {
        match self {
            Self::DirectChat(_, DirectChatAction::Accepted(action))
            | Self::GroupChat(_, GroupChatAction::Accepted(action)) => Some(action),
            _ => None,
        }
    }

    pub fn preaccept(&self) -> Option<&PreacceptOp> {
        match self {
            Self::CodeInbox(_, _, CodeInboxOp::Preaccept(op)) => Some(op),
            _ => None,
        }
    }

    /// What a person wrote in a chat, before or after its request was accepted.
    pub fn chat_action(&self) -> Option<&ChatAction> {
        if let Some(op) = self.preaccept() {
            return Some(&op.action);
        }
        match self.accepted_chat_action()? {
            AcceptedChatAction::Chat(action) => Some(action),
            _ => None,
        }
    }

    /// The payload the frontend is notified with.
    pub fn payload(&self) -> Payload {
        match self {
            Self::CodeInbox(_, _, CodeInboxOp::ContactRequest(op)) => {
                let entry = CodeInboxEntry::ContactRequest(op.sealed.clone());
                Payload::Inbox(InboxBody::Code(entry))
            }
            Self::CodeInbox(_, _, CodeInboxOp::Preaccept(op)) => {
                Payload::Chat(op.action.clone().into())
            }
            Self::ReplyInbox(_, _, op) => Payload::Inbox(InboxBody::Reply(op.sealed.clone())),
            Self::DirectChat(_, action) => Payload::Chat(action.clone().into()),
            Self::GroupChat(_, action) => Payload::Chat(action.clone().into()),
            Self::DeviceGroup(_, action) => Payload::DeviceGroup(action.clone()),
        }
    }
}
