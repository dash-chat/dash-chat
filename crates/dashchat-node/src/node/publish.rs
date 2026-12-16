use tracing::debug;

use crate::TopicBody;
use crate::node::streams::StreamsError;

use super::*;

impl Node {
    pub(super) async fn publish(
        &self,
        topic: impl Into<TopicId>,
        payload: impl Into<Payload>,
        _alias: Option<&str>,
    ) -> Result<Header, anyhow::Error> {
        self.publish_at(topic, None, payload.into()).await
    }

    /// Publish into the sub-log at `path` of an inbox topic instead of the
    /// topic's own log.
    pub(super) async fn publish_to_path(
        &self,
        topic: InboxId,
        path: &str,
        payload: impl Into<Payload>,
    ) -> Result<Header, anyhow::Error> {
        self.publish_at(topic, Some(path), payload.into()).await
    }

    pub(super) async fn publish_contact_request(
        &self,
        topic: InboxId,
        sealed: Sealed<ContactRequest>,
    ) -> Result<Header, anyhow::Error> {
        let path = crate::topic::CONTACT_REQUESTS_LOG_PATH;
        self.publish_to_path(topic, path, sealed.retype()).await
    }

    pub(super) async fn publish_contact_accept(
        &self,
        topic: InboxId,
        sealed: Sealed<ContactRequestAccept>,
    ) -> Result<Header, anyhow::Error> {
        let path = crate::topic::CONTACT_ACCEPTS_LOG_PATH;
        self.publish_to_path(topic, path, sealed.retype()).await
    }

    #[tracing::instrument(skip_all, fields(me=?self.device_id().aliased()))]
    async fn publish_at(
        &self,
        topic: impl Into<TopicId>,
        path: Option<&str>,
        payload: Payload,
    ) -> Result<Header, anyhow::Error> {
        let topic: TopicId = topic.into();
        // A read-only node (the push extension) must never land here: what it
        // publishes under the shared key the running app never processes.
        if self.config.read_only {
            tracing::warn!(topic = ?topic.aliased(), payload = ?payload.aliased(), "read-only node publishing an operation");
        }

        debug!(topic = ?topic.aliased(), payload = ?payload.aliased(), "publish operation");

        let topic_type = self
            .local_store
            .topic_type(topic)
            .await?
            .ok_or_else(|| anyhow::anyhow!("publishing to a topic we do not hold"))?;
        let body = payload.to_wire(topic_type)?;

        // This only means the operation has been handed to the pipeline, not that it has been
        // published or processed yet.
        let process_fut = warn_if_slow(
            "awaiting publish",
            // Boxed: this future is inlined into every caller of `publish`, and p2panda's
            // space futures make it large enough to overflow their stacks.
            Box::pin(async {
                match (path, body) {
                    (Some(path), TopicBody::Inbox(sealed)) => {
                        self.streams.publish_to_path(topic, path, sealed).await
                    }
                    (Some(_), _) => Err(StreamsError::NotAPlainTopic(topic)),
                    (None, body) => self.streams.publish(topic, body).await,
                }
            }),
        )
        .await?;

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
    /// For inbox topics, this will be the log of contact requests.
    pub async fn app_message_log_id(&self, topic: TopicId) -> anyhow::Result<LogId> {
        Ok(if self.local_store.is_space(topic).await? {
            crate::topic::application_log_id(topic)
        } else {
            crate::topic::contact_requests_log_id(topic)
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
