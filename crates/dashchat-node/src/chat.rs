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

// pub type GroupChatId = Topic<crate::topic::kind::GroupChat>;
// pub type DirectChatId = Topic<crate::topic::kind::DirectChat>;
