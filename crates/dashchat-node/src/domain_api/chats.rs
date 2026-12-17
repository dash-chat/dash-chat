use crate::ChatId;

use super::{DomainApi, MessagesContext};

/// Operations on a specific chat.
pub struct ChatsContext<'a> {
    pub(crate) api: &'a DomainApi<'a>,
    pub(crate) chat_id: ChatId,
}

impl<'a> ChatsContext<'a> {
    pub fn messages(&'a self) -> MessagesContext<'a> {
        MessagesContext { chat_ctx: self }
    }
}
