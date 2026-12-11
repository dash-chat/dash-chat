mod message;
mod validation;
pub use message::*;
pub use validation::*;

use crate::Topic;

pub type ChatId = Topic<crate::topic::kind::Chat>;
pub type GroupChatId = ChatId;
pub type DirectChatId = ChatId;
pub type DeviceGroupId = Topic<crate::topic::kind::DeviceGroup>;

/// The id our direct chat with a peer goes by until the contact request
/// between us is accepted. Both of us derive the same one, and no space
/// exists at it: the chat goes by the id of its space once that is created.
pub fn pending_direct_chat_id(a: crate::DeviceId, b: crate::DeviceId) -> DirectChatId {
    let (first, second) = if a <= b { (a, b) } else { (b, a) };
    let mut hasher = blake3::Hasher::new_derive_key("dashchat pending direct chat v1");
    hasher.update(first.as_bytes());
    hasher.update(second.as_bytes());
    Topic::new(*hasher.finalize().as_bytes())
}

/// The one id the frontend knows a chat by, for as long as the chat exists.
/// A direct chat's operations live under another id once its contact request
/// is accepted, so this never goes into a payload: [`crate::Node`] turns it
/// into a [`ChatId`] on the way in and back on the way out.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    derive_more::Display,
)]
#[serde(transparent)]
#[display("{_0}")]
pub struct StableChatId(ChatId);

impl StableChatId {
    pub(crate) fn new(id: ChatId) -> Self {
        Self(id)
    }

    pub(crate) fn named(self) -> ChatId {
        self.0
    }

    /// The id as the frontend named it, when it names a topic that may be a chat.
    pub fn from_frontend(id: crate::TopicId) -> Self {
        Self(ChatId::from_topic_id(id))
    }

    /// The id as the frontend is told it, where it is told topics.
    pub fn to_frontend(self) -> crate::TopicId {
        self.0.into()
    }
}

// pub type GroupChatId = Topic<crate::topic::kind::GroupChat>;
// pub type DirectChatId = Topic<crate::topic::kind::DirectChat>;
