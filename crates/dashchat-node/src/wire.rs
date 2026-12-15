//! What an operation's body holds on the wire. Each kind of topic has its
//! own body type, so a body only decodes as something its topic may carry.

use std::collections::{BTreeMap, BTreeSet};

use p2panda::Hash;
use p2panda_core::cbor::{decode_cbor, encode_cbor};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::stores::{SpaceRole, TopicRole};
use crate::{
    AckedOp, ChatId, ChatMessageContent, ChatPayload, ChatReaction, DeviceGroupPayload, DeviceId,
    GroupInfo, InboxPayload, OpReference, Payload, Profile, Secret,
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

/// An operation's body before it is read as what its topic carries. Every
/// stream publishes and receives this one type, and [`Payload::from_wire`]
/// reads it by the role its topic is held with.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WireBody(ciborium::Value);

impl std::fmt::Debug for WireBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WireBody(..)")
    }
}

impl WireBody {
    /// Read back from the bytes of `body`, so that it equals the body a
    /// receiver decodes.
    pub fn encode<T: Serialize>(body: &T) -> Result<Self, WireError> {
        let bytes = encode_cbor(body).map_err(|err| WireError::Encode(err.to_string()))?;
        Self::from_bytes(&bytes)
    }

    pub fn decode<T: DeserializeOwned>(&self) -> Result<T, WireError> {
        self.0
            .deserialized()
            .map_err(|err| WireError::Decode(err.to_string()))
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, WireError> {
        decode_cbor(bytes).map_err(|err| WireError::Decode(err.to_string()))
    }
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
    /// The body that carries this payload on a topic held with `role`.
    pub fn to_wire(self, role: TopicRole) -> Result<WireBody, WireError> {
        match (role, self) {
            (TopicRole::Inbox(_), Payload::Inbox(sealed)) => WireBody::encode(&sealed),
            (TopicRole::Space(SpaceRole::DeviceGroup), Payload::DeviceGroup(payload)) => {
                WireBody::encode(&payload)
            }
            (TopicRole::Space(SpaceRole::DirectChat), Payload::Chat(payload)) => {
                WireBody::encode(&DirectChatAction::try_from(payload)?)
            }
            (TopicRole::Space(SpaceRole::GroupChat), Payload::Chat(payload)) => {
                WireBody::encode(&GroupChatAction::try_from(payload)?)
            }
            _ => Err(WireError::OutOfScope),
        }
    }

    /// Read `body` as what a topic held with `role` carries.
    pub fn from_wire(role: TopicRole, body: &WireBody) -> Result<Self, WireError> {
        Ok(match role {
            TopicRole::Inbox(_) => Payload::Inbox(body.decode::<InboxPayload>()?),
            TopicRole::Space(SpaceRole::DeviceGroup) => {
                Payload::DeviceGroup(body.decode::<DeviceGroupPayload>()?)
            }
            TopicRole::Space(SpaceRole::DirectChat) => {
                Payload::Chat(body.decode::<DirectChatAction>()?.into())
            }
            TopicRole::Space(SpaceRole::GroupChat) => {
                Payload::Chat(body.decode::<GroupChatAction>()?.into())
            }
        })
    }

    pub fn from_wire_bytes(role: TopicRole, bytes: &[u8]) -> Result<Self, WireError> {
        Self::from_wire(role, &WireBody::from_bytes(bytes)?)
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
    use crate::stores::InboxRole;

    const DIRECT: TopicRole = TopicRole::Space(SpaceRole::DirectChat);
    const GROUP: TopicRole = TopicRole::Space(SpaceRole::GroupChat);
    const DEVICES: TopicRole = TopicRole::Space(SpaceRole::DeviceGroup);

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
    fn a_payload_reads_back_under_the_role_it_was_written_for() {
        for (role, payload) in [
            (DIRECT, message()),
            (GROUP, message()),
            (DIRECT, invitation()),
            (GROUP, group_info()),
            (
                DEVICES,
                Payload::DeviceGroup(DeviceGroupPayload::BlockAgent(
                    DeviceId::from(p2panda::SigningKey::generate().verifying_key()).into(),
                )),
            ),
        ] {
            let body = payload.clone().to_wire(role).unwrap();
            assert_eq!(Payload::from_wire(role, &body).unwrap(), payload);
        }
    }

    #[test]
    fn a_payload_is_not_written_where_it_does_not_belong() {
        for (role, payload) in [
            (GROUP, invitation()),
            (DIRECT, group_info()),
            (DEVICES, message()),
            (TopicRole::Inbox(InboxRole::Advertised), invitation()),
        ] {
            assert!(matches!(payload.to_wire(role), Err(WireError::OutOfScope)));
        }
    }

    #[test]
    fn a_body_does_not_read_under_another_role() {
        let invitation = invitation().to_wire(DIRECT).unwrap();
        let info = group_info().to_wire(GROUP).unwrap();

        assert!(Payload::from_wire(GROUP, &invitation).is_err());
        assert!(Payload::from_wire(DIRECT, &info).is_err());
        for role in [DEVICES, TopicRole::Inbox(InboxRole::Advertised)] {
            assert!(Payload::from_wire(role, &invitation).is_err());
            assert!(Payload::from_wire(role, &info).is_err());
        }
    }

    /// An operation's reference is taken from its body's bytes, so the body
    /// has to encode the same way whether or not it passed through
    /// [`WireBody`].
    #[test]
    fn a_body_encodes_as_the_action_it_holds() {
        let Payload::Chat(payload) = message() else {
            unreachable!()
        };
        let action = DirectChatAction::try_from(payload).unwrap();
        let body = WireBody::encode(&action).unwrap();

        let bytes = encode_cbor(&body).unwrap();
        assert_eq!(bytes, encode_cbor(&action).unwrap());
        assert_eq!(WireBody::from_bytes(&bytes).unwrap(), body);
    }
}
