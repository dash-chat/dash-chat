use p2panda::Hash;

use crate::{OutgoingMedia, SendMessageError};

use super::ChatsContext;

/// Operations on the messages inside a specific chat.
pub struct MessagesContext<'a> {
    pub(crate) chat_ctx: &'a ChatsContext<'a>,
}

impl<'a> MessagesContext<'a> {
    pub async fn create(
        &self,
        message: impl Into<String>,
        media: Option<OutgoingMedia>,
        reply: Option<Hash>,
    ) -> Result<p2panda::operation::Header, SendMessageError> {
        self.chat_ctx
            .api
            .node
            .send_message(self.chat_ctx.chat_id, message, media, reply)
            .await
    }
}
