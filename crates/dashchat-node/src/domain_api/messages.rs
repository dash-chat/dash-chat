use p2panda::Hash;

use crate::{
    ChatId, ChatMessageContent, Node, OutgoingMedia, ReplyCandidate, SendMessageError, TopicId,
    blob_sync::SENTINEL_OP_HASH,
};

/// Operations on the messages inside a specific chat.
pub struct MessagesContext<'a> {
    pub(crate) node: &'a Node,
    pub(crate) chat_id: ChatId,
}

impl<'a> MessagesContext<'a> {
    pub async fn create(
        &self,
        message: impl Into<String>,
        media: Option<OutgoingMedia>,
        reply: Option<Hash>,
    ) -> Result<p2panda::operation::Header, SendMessageError> {
        let node = self.node;
        let chat_id = node.current_chat_id(self.chat_id).await?;

        if let Some(target) = reply {
            let valid_ops = node.valid_chat_ops(chat_id).await?;
            ReplyCandidate {
                target,
                self_hash: None,
            }
            .validate(&valid_ops)?;
        }

        let reply = match reply {
            Some(target) => Some(node.op_reference(chat_id, target).await?),
            None => None,
        };

        let meta = if let Some(media) = media {
            Some(
                node.store_media(chat_id.into(), SENTINEL_OP_HASH, media)
                    .await?,
            )
        } else {
            None
        };
        let lamport = node.next_lamport(chat_id).await?;
        let message = ChatMessageContent::new(message, meta.clone(), reply, lamport);
        let header = node.send_message_raw(chat_id, message).await?;
        if let Some(bundle) = meta {
            let topic_id: TopicId = chat_id.into();
            for item in bundle.iter() {
                if let Err(err) = node
                    .require_blob_sync()?
                    .retag_blob(topic_id, node.device_id(), header.hash(), item.hash())
                    .await
                {
                    tracing::warn!(?err, "failed to retag blob after operation creation");
                }
            }
        }
        Ok(header)
    }
}
