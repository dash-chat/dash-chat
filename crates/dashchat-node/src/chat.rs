mod message;
mod validation;
pub use message::*;
pub use validation::*;

pub use crate::topic::{ChatId, DeviceGroupId};

/// The id our direct chat with a peer goes by until the contact request
/// between us is accepted. Both of us derive the same one, and no space
/// exists at it: the chat goes by the id of its space once that is created.
pub fn pending_direct_chat_id(a: crate::DeviceId, b: crate::DeviceId) -> ChatId {
    let (first, second) = if a <= b { (a, b) } else { (b, a) };
    let mut hasher = blake3::Hasher::new_derive_key("dashchat pending direct chat v1");
    hasher.update(first.as_bytes());
    hasher.update(second.as_bytes());
    ChatId::new(*hasher.finalize().as_bytes())
}
