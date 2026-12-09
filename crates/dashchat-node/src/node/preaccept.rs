use p2panda::streams::ProcessedOperation;

use crate::stores::PreacceptLog;

use super::*;

/// A chat operation read from a preaccept log.
pub(crate) struct PreacceptOp {
    pub chat_id: ChatId,
    /// The other party of the direct chat.
    pub peer: DeviceId,
    pub payload: ChatPayload,
    /// `payload` as its author encoded it, wrapped in [`Payload::Chat`].
    pub plaintext: Vec<u8>,
}

impl Node {
    /// Publish a chat operation: into the chat's space or, in a direct chat
    /// whose contact request has not been accepted yet, into our preaccept log
    /// on the peer's inbox.
    pub(super) async fn publish_chat(
        &self,
        chat_id: ChatId,
        payload: ChatPayload,
    ) -> anyhow::Result<Header> {
        let chat_id = self.settled_chat(chat_id).await?;
        match self.unaccepted_request_inbox(chat_id).await? {
            Some((inbox, peer)) => self.publish_preaccept(chat_id, inbox, peer, payload).await,
            None => self.publish(chat_id, Payload::Chat(payload), None).await,
        }
    }

    /// If `chat_id` is the placeholder id of a contact request that was
    /// accepted since, returns the space the direct chat moved to. Otherwise
    /// returns the input as is.
    async fn settled_chat(&self, chat_id: ChatId) -> anyhow::Result<ChatId> {
        let Some(peer) = self.projection.direct_chat_peer(chat_id).await? else {
            return Ok(chat_id);
        };
        let settled = self.projection.accepted_direct_chat(peer).await?;
        Ok(settled.unwrap_or(chat_id))
    }

    /// The inbox we requested contact on and its owner, when `chat_id` is the
    /// direct chat of that request and the owner has not accepted it yet.
    async fn unaccepted_request_inbox(
        &self,
        chat_id: ChatId,
    ) -> anyhow::Result<Option<(Topic<kind::Inbox>, DeviceId)>> {
        let Some(peer) = self.projection.direct_chat_peer(chat_id).await? else {
            return Ok(None);
        };
        if self.is_accepted_contact(peer).await? {
            return Ok(None);
        }
        let requested = self
            .local_store
            .get_requested_inbox_topics_with_owner()
            .await?;
        Ok(requested
            .into_iter()
            .find(|(_, owner)| *owner == peer)
            .map(|(inbox, _)| (inbox.topic, peer)))
    }

    async fn publish_preaccept(
        &self,
        chat_id: ChatId,
        inbox: Topic<kind::Inbox>,
        peer: DeviceId,
        payload: ChatPayload,
    ) -> anyhow::Result<Header> {
        let log = PreacceptLog {
            inbox,
            sender: self.device_id(),
        };
        let plaintext = InboxPlaintext::Preaccept {
            direct_chat_id: chat_id,
            payload: Payload::Chat(payload).as_bytes()?,
        };
        let sealed = self.sealed_payload(inbox, peer, &plaintext)?;
        self.publish_to_path(inbox, &log.path(), sealed).await
    }

    /// The chat operation `operation` carries, if it sits in a preaccept log
    /// between us and someone else.
    pub(crate) async fn preaccept_op(
        &self,
        operation: &ProcessedOperation<Payload>,
    ) -> anyhow::Result<Option<PreacceptOp>> {
        let Payload::Inbox(sealed) = operation.message() else {
            return Ok(None);
        };
        let header = operation.processed().header();
        self.open_preaccept(
            operation.topic(),
            DeviceId::from(operation.author()),
            header.extensions.log_id().into(),
            sealed,
        )
        .await
    }

    async fn open_preaccept(
        &self,
        topic: TopicId,
        author: DeviceId,
        log_id: crate::LogId,
        sealed: &Sealed<InboxPlaintext>,
    ) -> anyhow::Result<Option<PreacceptOp>> {
        let log = PreacceptLog {
            inbox: Topic::<kind::Untyped>::from(topic).upcast(),
            sender: author,
        };
        if log.log_id() != log_id {
            return Ok(None);
        }
        let Ok(InboxPlaintext::Preaccept {
            direct_chat_id,
            payload: plaintext,
        }) = sealed.open(&self.node_keys.private_key, topic, author)
        else {
            return Ok(None);
        };
        let Ok(Payload::Chat(payload)) = Payload::from_bytes(&plaintext) else {
            return Ok(None);
        };
        Ok(Some(PreacceptOp {
            chat_id: direct_chat_id,
            peer: self.sealed_peer(topic, author, sealed)?,
            payload,
            plaintext,
        }))
    }

    /// What was written into the direct chat `chat_id` before its contact
    /// request was accepted, by either side, in no particular order. This
    /// includes operations that name another id for the same chat: the
    /// placeholder id of either side's request.
    pub async fn preaccept_chat_ops(
        &self,
        chat_id: ChatId,
    ) -> anyhow::Result<Vec<(Header, ChatPayload)>> {
        let Some(peer) = self.projection.direct_chat_peer(chat_id).await? else {
            return Ok(vec![]);
        };
        let mut ops = Vec::new();
        for log in self.projection.preaccept_logs_with(peer).await? {
            for op in self
                .op_store
                .get_log(&log.sender, &log.log_id(), None)
                .await?
            {
                let Ok(Some(body)) = &op.body else {
                    continue;
                };
                let Ok(Payload::Inbox(sealed)) = Payload::try_from_body(body) else {
                    continue;
                };
                let opened = self
                    .open_preaccept(log.inbox.into(), log.sender, log.log_id(), &sealed)
                    .await?;
                let Some(preaccept) = opened else {
                    continue;
                };
                if self.projection.direct_chat_peer(preaccept.chat_id).await? == Some(peer) {
                    ops.push((op.header, preaccept.payload));
                }
            }
        }
        Ok(ops)
    }
}
