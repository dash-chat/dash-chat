use crate::{ChatId, Node};

mod chats;
mod messages;

pub use chats::ChatsContext;
pub use messages::MessagesContext;

/// A domain-oriented facade over [`Node`].
///
/// The entry point is [`Node::domain_api`].
pub struct DomainApi<'a> {
    pub(crate) node: &'a Node,
}

impl<'a> DomainApi<'a> {
    pub(crate) fn new(node: &'a Node) -> Self {
        Self { node }
    }

    pub fn chats(&self, chat_id: ChatId) -> ChatsContext<'a> {
        ChatsContext {
            node: self.node,
            chat_id,
        }
    }
}

impl Node {
    /// The domain-oriented API entry point.
    pub fn domain_api(&self) -> DomainApi<'_> {
        DomainApi::new(self)
    }
}
