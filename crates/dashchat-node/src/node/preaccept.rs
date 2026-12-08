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

    /// If `chat_id` points to a space which lost the tie-break of a crossed
    /// request, returns the `ChatId` of the space that won. Otherwise returns
    /// the input as is.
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
        if !payload.allowed_before_accept() {
            return Ok(None);
        }
        Ok(Some(PreacceptOp {
            chat_id: direct_chat_id,
            peer: self.sealed_peer(topic, author, sealed)?,
            payload,
            plaintext,
        }))
    }

    /// What was written into `chat_id` before its contact request was
    /// accepted, by either side, in no particular order. If any pre-accept
    /// operations were also replayed into the chat space, those are omitted.
    /// An operation whose payload was deleted comes with `None` for payload.
    pub async fn preaccept_chat_ops(
        &self,
        chat_id: ChatId,
    ) -> anyhow::Result<Vec<(Header, Option<ChatPayload>)>> {
        let settled = match self.projection.direct_chat_peer(chat_id).await? {
            Some(peer) => self.projection.accepted_direct_chat(peer).await?,
            None => None,
        };
        let mut ops = Vec::new();
        for log in self.projection.preaccept_logs(chat_id).await? {
            for (header, op) in self.read_preaccept_log(log).await? {
                let Some(op) = op else {
                    let hash = header.hash();
                    if self
                        .projection
                        .was_processed_in(chat_id.into(), hash)
                        .await?
                    {
                        ops.push((header, None));
                    }
                    continue;
                };
                if op.chat_id != chat_id {
                    continue;
                }
                let replayed = match settled {
                    Some(space) => self.is_replayed(space, &header, &op).await?,
                    None => false,
                };
                if !replayed {
                    ops.push((header, Some(op.payload)));
                }
            }
        }
        Ok(ops)
    }

    /// The operations of a preaccept log, in the order their author wrote
    /// them. Each comes with the chat operation it carries, or with `None`
    /// if its payload was deleted. Operations in the log that are not
    /// preaccept operations are left out.
    async fn read_preaccept_log(
        &self,
        log: PreacceptLog,
    ) -> anyhow::Result<Vec<(Header, Option<PreacceptOp>)>> {
        let mut ops = Vec::new();
        for op in self
            .op_store
            .get_log(&log.sender, &log.log_id(), None)
            .await?
        {
            let Ok(body) = &op.body else {
                continue;
            };
            let Some(body) = body else {
                ops.push((op.header, None));
                continue;
            };
            let Ok(Payload::Inbox(sealed)) = Payload::try_from_body(body) else {
                continue;
            };
            let opened = self
                .open_preaccept(log.inbox.into(), log.sender, log.log_id(), &sealed)
                .await?;
            if let Some(preaccept) = opened {
                ops.push((op.header, Some(preaccept)));
            }
        }
        Ok(ops)
    }

    async fn is_replayed(
        &self,
        space: ChatId,
        header: &Header,
        op: &PreacceptOp,
    ) -> anyhow::Result<bool> {
        let reference = OpReference::content_v1(
            DeviceId::from(header.verifying_key),
            header.extensions.timestamp().into(),
            &op.plaintext,
        );
        self.projection.is_in_space(space, &reference).await
    }

    /// Run [`Self::replay_preaccept`] in the background. It can't run inline
    /// because it publishes, which needs the processor this is called from,
    /// and because it waits until we are admitted to the space.
    pub(crate) fn spawn_preaccept_replay(&self, peer: DeviceId) {
        if self.config.read_only {
            return;
        }
        let node = self.clone();
        tokio::spawn(async move {
            if let Err(err) = node.replay_preaccept(peer).await {
                tracing::warn!(?err, peer = ?peer.aliased(), "failed to replay preaccept messages");
            }
        });
    }

    /// Once the contact request between us and `peer` is accepted, publish
    /// everything we wrote to them before acceptance into the space that our
    /// direct chat settled on, keeping each operation's original timestamp.
    /// When the space holds everything from both sides' preaccept logs, stop
    /// reading the logs.
    ///
    /// This is safe to run any number of times, because an operation that
    /// the space already holds is not published again.
    async fn replay_preaccept(&self, peer: DeviceId) -> anyhow::Result<()> {
        let Some(space) = self.projection.accepted_direct_chat(peer).await? else {
            return Ok(());
        };
        if self.projection.preaccept_logs_with(peer).await?.is_empty() {
            return Ok(());
        }
        self.streams.space(space.into()).await?.joined().await?;

        let _replaying = self.preaccept_replay.lock().await;
        let mut all_replayed = true;
        // The logs are read again here, because a new one may have appeared
        // while we waited above, and every log found is forgotten below.
        for log in self.projection.preaccept_logs_with(peer).await? {
            for (header, op) in self.read_preaccept_log(log).await? {
                let Some(op) = op else {
                    // A deleted message has no payload left to publish
                    // into the space, so its placeholder can only be drawn
                    // from this log, which must therefore stay read.
                    if self
                        .projection
                        .is_deleted_for_everyone(header.hash())
                        .await?
                    {
                        all_replayed = false;
                    }
                    continue;
                };
                if self.is_replayed(space, &header, &op).await? {
                    continue;
                }
                let ours = log.sender == self.device_id();
                if !ours || !self.replay_preaccept_op(space, &header, op).await? {
                    all_replayed = false;
                }
            }
        }
        if all_replayed {
            // TODO: publish an operation with the prune flag on the log we
            // authored, and drop both logs.
            self.projection.forget_preaccept_logs(peer).await?;
        }
        Ok(())
    }

    /// Publish a preaccept operation into `space`, and return whether that
    /// was done. It is skipped if the payload would encode differently today
    /// than when it was written, because the copy would then get a different
    /// reference and not be recognised as the same operation.
    async fn replay_preaccept_op(
        &self,
        space: ChatId,
        header: &Header,
        op: PreacceptOp,
    ) -> anyhow::Result<bool> {
        let payload = Payload::Chat(op.payload);
        if payload.as_bytes()? != op.plaintext {
            tracing::warn!(op = ?header.hash().aliased(), "preaccept operation no longer encodes as written, not replaying it");
            return Ok(false);
        }
        let process_fut = Box::pin(self.streams.republish(
            space.into(),
            payload,
            header.extensions.timestamp(),
        ))
        .await?;
        process_fut.await?;
        Ok(true)
    }
}
