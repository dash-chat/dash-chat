//! An operation read as what the type of its topic and its log let it be.
//! `Node::topic_op` is the only place that builds one, so whatever handles a
//! [`TopicOp`] never meets a payload outside the topic and log it was written in.

use crate::stores::{
    CodeInboxId, CodeInboxSide, DirectChatId, GroupChatId, ReplyInboxId, ReplyInboxSide,
};
use crate::topic::kind;
use crate::{
    AgentId, ChatId, ChatPayload, DeviceGroupId, DeviceGroupPayload, DeviceId, Profile, Topic,
};

pub enum TopicOp {
    DirectChat(DirectChatId, ChatPayload),
    GroupChat(GroupChatId, ChatPayload),
    DeviceGroup(DeviceGroupId, DeviceGroupPayload),
    CodeInbox(CodeInboxId, CodeInboxSide, CodeInboxOp),
    ReplyInbox(ReplyInboxId, ReplyInboxSide, ContactAcceptOp),
}

/// A code inbox message that this device wrote or can open.
pub enum CodeInboxOp {
    ContactRequest(ContactRequestOp),
    Preaccept(PreacceptOp),
}

pub struct ContactRequestOp {
    /// The other party of the exchange.
    pub peer: DeviceId,
    pub profile: Profile,
    pub keybundle: p2panda::spaces::Member,
    pub agent_id: AgentId,
    pub reply_topic: Topic<kind::Inbox>,
    pub expires_at: u64,
}

/// The acceptance of a contact request, on a reply inbox, that this device
/// wrote or can open.
pub struct ContactAcceptOp {
    /// The other party of the exchange.
    pub peer: DeviceId,
    pub profile: Profile,
    pub keybundle: p2panda::spaces::Member,
    pub agent_id: AgentId,
    pub direct_chat_id: ChatId,
}

/// A chat operation read from a preaccept log.
pub struct PreacceptOp {
    /// The id the direct chat goes by until its request is accepted.
    pub chat_id: ChatId,
    /// The other party of the direct chat.
    pub peer: DeviceId,
    pub payload: ChatPayload,
    /// `payload` as its author encoded it, wrapped in [`crate::Payload::Chat`].
    pub plaintext: Vec<u8>,
}

impl TopicOp {
    pub fn preaccept(&self) -> Option<&PreacceptOp> {
        match self {
            Self::CodeInbox(_, _, CodeInboxOp::Preaccept(op)) => Some(op),
            _ => None,
        }
    }

    /// What was written in a chat, before or after its request was accepted.
    pub fn chat_payload(&self) -> Option<&ChatPayload> {
        match self {
            Self::DirectChat(_, payload) | Self::GroupChat(_, payload) => Some(payload),
            _ => self.preaccept().map(|op| &op.payload),
        }
    }
}
