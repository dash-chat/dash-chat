//! What each type of topic carries. A topic type has its own body type, so
//! a body only decodes as something its topic may carry, and its own set of
//! logs, so an operation is only read as what its log holds.

mod code_inbox;
mod reply_inbox;
mod space;

pub use code_inbox::{CodeInboxEntry, CodeInboxLog};
pub use reply_inbox::ReplyInboxLog;
pub use space::{DeviceGroupLog, DirectChatLog, GroupChatLog};

use std::collections::{BTreeMap, BTreeSet};

use p2panda::Hash;
use p2panda_core::cbor::{decode_cbor, encode_cbor};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::payload::{
    DeleteForMePayload, PendingContactRequest, ReadMessagesPayload, ReportContactPayload,
};
use crate::stores::TopicType;
use crate::{
    AckedOp, AgentId, ChatId, ChatMessageContent, ChatPayload, ChatReaction, ContactRequestAccept,
    DeviceId, GroupInfo, OpReference, Payload, Profile, Sealed, Secret,
};

#[derive(Debug, thiserror::Error)]
pub enum WireError {
    #[error("the payload is not one its topic carries")]
    OutOfScope,
    #[error("failed to encode the body: {0}")]
    Encode(String),
    #[error("failed to decode the body: {0}")]
    Decode(String),
}

/// A body published into a space, as the type of space it is written to
/// carries it. Each topic type has a stream of its own body type.
#[derive(Clone, Debug, PartialEq)]
pub enum TopicBody {
    DeviceGroup(DeviceGroupAction),
    DirectChat(DirectChatAction),
    GroupChat(GroupChatAction),
}

/// What the stream of an inbox carries, by the type of inbox.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum InboxBody {
    Code(CodeInboxEntry),
    Reply(Sealed<ContactRequestAccept>),
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, WireError> {
    decode_cbor(bytes).map_err(|err| WireError::Decode(err.to_string()))
}

/// What a person writes in a chat. This is all that may be written to
/// someone before the contact request with them is accepted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum ChatAction {
    Message(ChatMessageContent),
    EditMessage {
        message: Secret<String>,
        target: OpReference,
    },
    DeleteMessage {
        targets: BTreeSet<OpReference>,
    },
    Reaction(ChatReaction),
}

impl crate::Cbor for ChatAction {}

/// What the members of any chat space may write in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum AcceptedChatAction {
    Chat(ChatAction),
    SetProfile(Profile),
    MessageAck { acks: BTreeMap<DeviceId, AckedOp> },
}

/// The body of an operation in a direct chat's space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum DirectChatAction {
    Accepted(AcceptedChatAction),
    JoinGroup {
        chat_id: ChatId,
        add_member_operation_hash: Hash,
    },
}

impl crate::Cbor for DirectChatAction {}

/// The body of an operation in a group chat's space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum GroupChatAction {
    Accepted(AcceptedChatAction),
    GroupInfo(GroupInfo),
}

/// The body of an operation in our device group's space, which only our
/// own devices write.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum DeviceGroupAction {
    /// My own profile, the record of truth that my devices share. The copies
    /// in [`ChatPayload::SetProfile`] are how it reaches other people.
    SetProfile(Profile),
    AddContact {
        agent_id: AgentId,
        direct_chat_topic_id: ChatId,
        /// The contact's device that the direct chat is with, so the marker
        /// says whose chat `direct_chat_topic_id` is whatever was replayed
        /// before it.
        device_pubkey: DeviceId,
    },
    PendingContactRequest(PendingContactRequest),
    RejectContactRequest(AgentId),
    BlockAgent(AgentId),
    UnblockAgent(AgentId),
    ReadMessages(ReadMessagesPayload),
    DeleteForMe(DeleteForMePayload),
    ReportContact(ReportContactPayload),
}

impl From<ChatAction> for ChatPayload {
    fn from(action: ChatAction) -> Self {
        match action {
            ChatAction::Message(message) => Self::Message(message),
            ChatAction::EditMessage { message, target } => Self::EditMessage { message, target },
            ChatAction::DeleteMessage { targets } => Self::DeleteMessage { targets },
            ChatAction::Reaction(reaction) => Self::Reaction(reaction),
        }
    }
}

impl From<AcceptedChatAction> for ChatPayload {
    fn from(action: AcceptedChatAction) -> Self {
        match action {
            AcceptedChatAction::Chat(action) => action.into(),
            AcceptedChatAction::SetProfile(profile) => Self::SetProfile(profile),
            AcceptedChatAction::MessageAck { acks } => Self::MessageAck { acks },
        }
    }
}

impl From<DirectChatAction> for ChatPayload {
    fn from(action: DirectChatAction) -> Self {
        match action {
            DirectChatAction::Accepted(action) => action.into(),
            DirectChatAction::JoinGroup {
                chat_id,
                add_member_operation_hash,
            } => Self::JoinGroup {
                chat_id,
                add_member_operation_hash,
            },
        }
    }
}

impl From<GroupChatAction> for ChatPayload {
    fn from(action: GroupChatAction) -> Self {
        match action {
            GroupChatAction::Accepted(action) => action.into(),
            GroupChatAction::GroupInfo(info) => Self::GroupInfo(info),
        }
    }
}

impl TryFrom<ChatPayload> for ChatAction {
    /// The payload, when it is not something a person writes in a chat.
    type Error = ChatPayload;

    fn try_from(payload: ChatPayload) -> Result<Self, ChatPayload> {
        Ok(match payload {
            ChatPayload::Message(message) => Self::Message(message),
            ChatPayload::EditMessage { message, target } => Self::EditMessage { message, target },
            ChatPayload::DeleteMessage { targets } => Self::DeleteMessage { targets },
            ChatPayload::Reaction(reaction) => Self::Reaction(reaction),
            other => return Err(other),
        })
    }
}

impl TryFrom<ChatPayload> for AcceptedChatAction {
    /// The payload, when a chat of only one kind carries it.
    type Error = ChatPayload;

    fn try_from(payload: ChatPayload) -> Result<Self, ChatPayload> {
        match ChatAction::try_from(payload) {
            Ok(action) => Ok(Self::Chat(action)),
            Err(ChatPayload::SetProfile(profile)) => Ok(Self::SetProfile(profile)),
            Err(ChatPayload::MessageAck { acks }) => Ok(Self::MessageAck { acks }),
            Err(other) => Err(other),
        }
    }
}

impl TryFrom<ChatPayload> for DirectChatAction {
    type Error = WireError;

    fn try_from(payload: ChatPayload) -> Result<Self, WireError> {
        match AcceptedChatAction::try_from(payload) {
            Ok(action) => Ok(Self::Accepted(action)),
            Err(ChatPayload::JoinGroup {
                chat_id,
                add_member_operation_hash,
            }) => Ok(Self::JoinGroup {
                chat_id,
                add_member_operation_hash,
            }),
            Err(_) => Err(WireError::OutOfScope),
        }
    }
}

impl TryFrom<ChatPayload> for GroupChatAction {
    type Error = WireError;

    fn try_from(payload: ChatPayload) -> Result<Self, WireError> {
        match AcceptedChatAction::try_from(payload) {
            Ok(action) => Ok(Self::Accepted(action)),
            Err(ChatPayload::GroupInfo(info)) => Ok(Self::GroupInfo(info)),
            Err(_) => Err(WireError::OutOfScope),
        }
    }
}

impl Payload {
    /// The body that carries this payload in a space of `topic_type`.
    pub fn to_wire(self, topic_type: TopicType) -> Result<TopicBody, WireError> {
        match (topic_type, self) {
            (TopicType::DeviceGroup, Payload::DeviceGroup(payload)) => {
                Ok(TopicBody::DeviceGroup(payload))
            }
            (TopicType::DirectChat, Payload::Chat(payload)) => {
                Ok(TopicBody::DirectChat(payload.try_into()?))
            }
            (TopicType::GroupChat, Payload::Chat(payload)) => {
                Ok(TopicBody::GroupChat(payload.try_into()?))
            }
            _ => Err(WireError::OutOfScope),
        }
    }

    /// Read the stored `bytes` of a body as what a topic of `topic_type`
    /// carries.
    pub fn from_wire_bytes(topic_type: TopicType, bytes: &[u8]) -> Result<Self, WireError> {
        Ok(match topic_type {
            TopicType::CodeInbox => Payload::Inbox(InboxBody::Code(decode(bytes)?)),
            TopicType::ReplyInbox => Payload::Inbox(InboxBody::Reply(decode(bytes)?)),
            TopicType::DeviceGroup => Payload::DeviceGroup(decode::<DeviceGroupAction>(bytes)?),
            TopicType::DirectChat => Payload::Chat(decode::<DirectChatAction>(bytes)?.into()),
            TopicType::GroupChat => Payload::Chat(decode::<GroupChatAction>(bytes)?.into()),
        })
    }
}

impl TopicBody {
    /// The bytes p2panda writes for this body.
    pub fn to_bytes(&self) -> Result<Vec<u8>, WireError> {
        match self {
            Self::DeviceGroup(body) => encode_cbor(body),
            Self::DirectChat(body) => encode_cbor(body),
            Self::GroupChat(body) => encode_cbor(body),
        }
        .map_err(|err| WireError::Encode(err.to_string()))
    }
}

impl ChatPayload {
    /// The encoded [`ChatAction`] this payload carries, if it carries one.
    /// It is what the operation's [`OpReference`] is taken from, so that
    /// the reference is the same in every log the action is written to.
    pub fn chat_action_bytes(&self) -> Result<Option<Vec<u8>>, WireError> {
        let Ok(action) = ChatAction::try_from(self.clone()) else {
            return Ok(None);
        };
        encode_cbor(&action)
            .map(Some)
            .map_err(|err| WireError::Encode(err.to_string()))
    }
}

/// The message `bytes` carry, if they are the body of one. A message is
/// encoded the same way in a direct chat and in a group chat.
pub(crate) fn chat_message(bytes: &[u8]) -> Option<ChatMessageContent> {
    match decode_cbor(bytes) {
        Ok(DirectChatAction::Accepted(AcceptedChatAction::Chat(ChatAction::Message(message)))) => {
            Some(message)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIRECT: TopicType = TopicType::DirectChat;
    const GROUP: TopicType = TopicType::GroupChat;
    const DEVICES: TopicType = TopicType::DeviceGroup;

    fn message() -> Payload {
        Payload::Chat(ChatPayload::Message(ChatMessageContent::text_only("hi")))
    }

    fn invitation() -> Payload {
        Payload::Chat(ChatPayload::JoinGroup {
            chat_id: ChatId::random(),
            add_member_operation_hash: Hash::digest(b"none"),
        })
    }

    fn group_info() -> Payload {
        Payload::Chat(ChatPayload::GroupInfo(GroupInfo {
            name: "climbing".into(),
            description: None,
            image: None,
        }))
    }

    #[test]
    fn a_payload_reads_back_under_the_topic_type_it_was_written_for() {
        for (topic_type, payload) in [
            (DIRECT, message()),
            (GROUP, message()),
            (DIRECT, invitation()),
            (GROUP, group_info()),
            (
                DEVICES,
                Payload::DeviceGroup(DeviceGroupAction::BlockAgent(
                    DeviceId::from(p2panda::SigningKey::generate().verifying_key()).into(),
                )),
            ),
        ] {
            let bytes = payload
                .clone()
                .to_wire(topic_type)
                .unwrap()
                .to_bytes()
                .unwrap();
            assert_eq!(
                Payload::from_wire_bytes(topic_type, &bytes).unwrap(),
                payload
            );
        }
    }

    #[test]
    fn a_payload_is_not_written_where_it_does_not_belong() {
        for (topic_type, payload) in [
            (GROUP, invitation()),
            (DIRECT, group_info()),
            (DEVICES, message()),
            (TopicType::CodeInbox, invitation()),
        ] {
            assert!(matches!(
                payload.to_wire(topic_type),
                Err(WireError::OutOfScope)
            ));
        }
    }

    #[test]
    fn a_body_does_not_read_under_another_topic_type() {
        let invitation = invitation().to_wire(DIRECT).unwrap().to_bytes().unwrap();
        let info = group_info().to_wire(GROUP).unwrap().to_bytes().unwrap();

        assert!(Payload::from_wire_bytes(GROUP, &invitation).is_err());
        assert!(Payload::from_wire_bytes(DIRECT, &info).is_err());
        for topic_type in [DEVICES, TopicType::CodeInbox] {
            assert!(Payload::from_wire_bytes(topic_type, &invitation).is_err());
            assert!(Payload::from_wire_bytes(topic_type, &info).is_err());
        }
    }
}
