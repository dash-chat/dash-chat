use tracing::debug;

use p2panda_core::Timestamp;

use crate::node::streams::{Body, ProcessFuture, StreamsError};
use crate::topics::TopicBody;
use crate::{CodeInboxEntry, CodeInboxLog, ReplyInboxLog, SealedEnvelope};

use super::*;

impl Node {
    pub(super) async fn publish(
        &self,
        topic: impl Into<TopicId>,
        payload: impl Into<Payload>,
        _alias: Option<&str>,
    ) -> Result<Header, anyhow::Error> {
        self.publish_at(topic, payload.into()).await
    }

    pub(super) async fn publish_code_inbox(
        &self,
        inbox: InboxId,
        entry: CodeInboxEntry,
    ) -> Result<Header, anyhow::Error> {
        let log = entry.log(self.device_id());
        self.publish_code_inbox_envelope(inbox, log, entry.envelope())
            .await
    }

    /// Publish `envelope` into `log` of the code inbox `inbox`, whatever it
    /// holds.
    pub(super) async fn publish_code_inbox_envelope(
        &self,
        inbox: InboxId,
        log: CodeInboxLog,
        envelope: SealedEnvelope,
    ) -> Result<Header, anyhow::Error> {
        self.warn_if_read_only(inbox.into());
        let path = log.path();
        let publishing = async {
            let stream = self.streams.stream::<SealedEnvelope>(inbox.into()).await?;
            stream.publish_to_path(&path, envelope).await
        };
        self.processed(publishing).await
    }

    pub(super) async fn publish_reply_inbox(
        &self,
        inbox: InboxId,
        sealed: Sealed<ContactRequestAccept>,
    ) -> Result<Header, anyhow::Error> {
        self.warn_if_read_only(inbox.into());
        let path = ReplyInboxLog::ContactAccepts.path();
        let publishing = async {
            let stream = self.streams.stream(inbox.into()).await?;
            stream.publish_to_path(path, sealed).await
        };
        self.processed(publishing).await
    }

    #[tracing::instrument(skip_all, fields(me=?self.device_id().aliased()))]
    async fn publish_at(
        &self,
        topic: impl Into<TopicId>,
        payload: Payload,
    ) -> Result<Header, anyhow::Error> {
        let topic: TopicId = topic.into();
        self.warn_if_read_only(topic);

        debug!(topic = ?topic.aliased(), payload = ?payload.aliased(), "publish operation");

        let topic_type = self
            .local_store
            .topic_type(topic)
            .await?
            .ok_or_else(|| anyhow::anyhow!("publishing to a topic we do not hold"))?;
        let body = payload.to_wire(topic_type)?;

        // Boxed: this future is inlined into every caller of `publish`, and p2panda's
        // space futures make it large enough to overflow their stacks.
        self.processed(Box::pin(self.publish_body(topic, body, None)))
            .await
    }

    /// Publish `body` into the space `topic`, whose stream has to carry
    /// bodies of its type. With a `timestamp`, the body is one its author
    /// first wrote elsewhere, at that time.
    pub(super) async fn publish_body(
        &self,
        topic: TopicId,
        body: TopicBody,
        timestamp: Option<Timestamp>,
    ) -> Result<ProcessFuture, StreamsError> {
        match body {
            TopicBody::DeviceGroup(body) => self.publish_into(topic, body, timestamp).await,
            TopicBody::DirectChat(body) => self.publish_into(topic, body, timestamp).await,
            TopicBody::GroupChat(body) => self.publish_into(topic, body, timestamp).await,
        }
    }

    async fn publish_into<M: Body>(
        &self,
        topic: TopicId,
        body: M,
        timestamp: Option<Timestamp>,
    ) -> Result<ProcessFuture, StreamsError> {
        let stream = self.streams.stream::<M>(topic.into()).await?;
        stream.publish(body, timestamp).await
    }

    /// A read-only node (the push extension) must never publish: what it
    /// publishes under the shared key the running app never processes.
    fn warn_if_read_only(&self, topic: TopicId) {
        if self.config.read_only {
            tracing::warn!(topic = ?topic.aliased(), "read-only node publishing an operation");
        }
    }

    /// Await an operation being handed to the pipeline, then published and
    /// processed on the system layer.
    async fn processed(
        &self,
        publishing: impl Future<Output = Result<ProcessFuture, StreamsError>>,
    ) -> Result<Header, anyhow::Error> {
        let process_fut = warn_if_slow("awaiting publish", publishing).await?;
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
            CodeInboxLog::ContactRequests.log_id(topic)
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
