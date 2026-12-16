//! An operation read as what its topic, its log and its author let it be.
//! `Node::classify` is the only place that builds one, so whatever handles a
//! [`ScopedOp`] never meets a payload outside the scope it was written in.

use crate::stores::{
    CodeInboxId, CodeInboxSide, DirectChatId, GroupChatId, ReplyInboxId, ReplyInboxSide,
};
use crate::{
    AcceptedChatAction, ChatAction, ChatId, DeviceGroupAction, DeviceId, DirectChatAction,
    GroupChatAction, InboxId, InboxPayload, InboxPlaintext, Payload,
};

pub enum ScopedOp {
    ContactExchange(ContactExchangeOp),
    Preaccept(PreacceptOp),
    DirectChat(DirectChatId, DirectChatAction),
    GroupChat(GroupChatId, GroupChatAction),
    DeviceGroup(DeviceGroupAction),
}

/// A contact request or its acceptance, on an inbox we hold, that this
/// device wrote or can open.
pub struct ContactExchangeOp {
    pub inbox: ExchangeInbox,
    /// The other party of the exchange.
    pub peer: DeviceId,
    pub sealed: InboxPayload,
    pub message: InboxPlaintext,
}

/// The inbox a contact exchange operation was read from.
#[derive(Clone, Copy)]
pub enum ExchangeInbox {
    Code(CodeInboxId, CodeInboxSide),
    Reply(ReplyInboxId, ReplyInboxSide),
}

impl ExchangeInbox {
    pub fn topic(&self) -> InboxId {
        match self {
            Self::Code(inbox, _) => **inbox,
            Self::Reply(inbox, _) => **inbox,
        }
    }
}

/// A chat operation read from a preaccept log.
pub struct PreacceptOp {
    /// The id the direct chat goes by until its request is accepted.
    pub chat_id: ChatId,
    /// The other party of the direct chat.
    pub peer: DeviceId,
    pub action: ChatAction,
}

impl ScopedOp {
    pub fn accepted_chat_action(&self) -> Option<&AcceptedChatAction> {
        match self {
            Self::DirectChat(_, DirectChatAction::Accepted(action))
            | Self::GroupChat(_, GroupChatAction::Accepted(action)) => Some(action),
            _ => None,
        }
    }

    /// What a person wrote in a chat, before or after its request was accepted.
    pub fn chat_action(&self) -> Option<&ChatAction> {
        match self {
            Self::Preaccept(op) => Some(&op.action),
            _ => match self.accepted_chat_action()? {
                AcceptedChatAction::Chat(action) => Some(action),
                _ => None,
            },
        }
    }

    /// The payload the frontend is notified with.
    pub fn payload(&self) -> Payload {
        match self {
            Self::ContactExchange(op) => Payload::Inbox(op.sealed.clone()),
            Self::Preaccept(op) => Payload::Chat(op.action.clone().into()),
            Self::DirectChat(_, action) => Payload::Chat(action.clone().into()),
            Self::GroupChat(_, action) => Payload::Chat(action.clone().into()),
            Self::DeviceGroup(payload) => Payload::DeviceGroup(payload.clone()),
        }
    }
}
