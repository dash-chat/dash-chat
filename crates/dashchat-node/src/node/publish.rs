use tracing::debug;

use crate::topic::TopicKind;

use super::*;

impl Node {
    #[tracing::instrument(skip_all, fields(me=?self.device_id().aliased()))]
    pub(super) async fn publish<K: TopicKind>(
        &self,
        topic: Topic<K>,
        payload: impl Into<Payload>,
        _alias: Option<&str>,
    ) -> Result<Header, anyhow::Error> {
        let payload: Payload = payload.into();
        let topic: TopicId = topic.into();
        let topic = match &payload {
            // An ack covers what its own space holds, so it stays there.
            Payload::Chat(ChatPayload::MessageAck { .. }) => topic,
            Payload::Chat(_) => self
                .chat_write_target(ChatId::from_topic_id(topic))
                .await?
                .into(),
            _ => topic,
        };
        // A read-only node (the push extension) must never land here: what it
        // publishes under the shared key the running app never processes.
        if self.config.read_only {
            tracing::warn!(topic = ?topic.aliased(), payload = ?payload.aliased(), "read-only node publishing an operation");
        }

        debug!(topic = ?topic.aliased(), payload = ?payload.aliased(), "publish operation");

        // This only means the operation has been handed to the pipeline, not that it has been
        // published or processed yet.
        let process_fut = warn_if_slow(
            "awaiting publish",
            // Boxed: this future is inlined into every caller of `publish`, and p2panda's
            // space futures make it large enough to overflow their stacks.
            Box::pin(self.streams.publish(topic, payload)),
        )
        .await?;
        self.published(process_fut).await
    }

    /// Publish a chat message into exactly `space`, dated when its author
    /// first wrote it in the other space of the same direct chat.
    pub(super) async fn publish_moved_message(
        &self,
        space: TopicId,
        message: ChatMessageContent,
        written_at: p2panda_core::Timestamp,
    ) -> Result<Header, anyhow::Error> {
        let payload = Payload::Chat(ChatPayload::Message(message));
        let process_fut = warn_if_slow(
            "awaiting publish",
            Box::pin(self.streams.publish_at(space, payload, written_at)),
        )
        .await?;
        self.published(process_fut).await
    }

    async fn published(
        &self,
        process_fut: streams::ProcessFuture,
    ) -> Result<Header, anyhow::Error> {
        // Now we await the operation being published and processed on the system layer.
        let header = warn_if_slow("awaiting process_fut", process_fut).await?;

        // Re-announce any still-unfetched blobs now that we've published.
        self.notify_blobs_changed();

        Ok(header)
    }
}

impl Node {
    /// Get the application LogId for a topic, i.e. where messages go for this topic.
    /// For Space-based topics, this will be the application log of the space.
    /// For other topics, this will be the log id derived from the topic itself.
    pub async fn app_message_log_id(&self, topic: TopicId) -> anyhow::Result<LogId> {
        Ok(if self.local_store.is_space(topic).await? {
            crate::topic::application_log_id(topic)
        } else {
            LogId::from_topic(topic)
        })
    }
}

/// Await `fut`, warning every 30s it is still pending.
pub(super) async fn warn_if_slow<F: std::future::Future>(what: &str, fut: F) -> F::Output {
    tokio::pin!(fut);
    let started = std::time::Instant::now();
    loop {
        match tokio::time::timeout(std::time::Duration::from_secs(30), &mut fut).await {
            Ok(out) => return out,
            Err(_) => tracing::warn!(
                "{what} has been pending for {}s",
                started.elapsed().as_secs()
            ),
        }
    }
}
