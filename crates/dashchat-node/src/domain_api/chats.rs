use crate::ChatId;
use crate::Node;

use super::MessagesContext;

/// Operations on a specific chat.
pub struct ChatsContext<'a> {
    pub(crate) node: &'a Node,
    pub(crate) chat_id: ChatId,
}

impl<'a> ChatsContext<'a> {
    pub fn messages(&self) -> MessagesContext<'a> {
        MessagesContext {
            node: self.node,
            chat_id: self.chat_id,
        }
    }
}
