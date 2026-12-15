use tokio::sync::Notify;

use crate::stores::HeldTopic;

use super::*;

impl Node {
    /// Mark a chat topic as having newly processed operations for the debounced
    /// [`ChatPayload::MessageAck`] writer to cover, and wake the writer.
    pub(super) fn mark_ack_topic_dirty(&self, chat_id: ChatId) {
        self.dirty_ack_topics
            .lock()
            .expect("dirty_ack_topics lock poisoned")
            .insert(chat_id);
        self.message_ack_trigger.notify_one();
    }

    /// Publish a [`ChatPayload::MessageAck`] for `chat_id` covering everything
    /// processed but not yet acked by this device. No-op when nothing new.
    async fn publish_ack_delta(&self, chat_id: ChatId) -> anyhow::Result<()> {
        let delta = self
            .projection
            .ack_delta(chat_id.into(), self.device_id())
            .await?;

        // In a direct chat only the contact whose request was accepted is
        // acked. Group membership implies mutual visibility, so group chats
        // ack every member.
        let (is_group_chat, contact) = match self.local_store.held_topic(chat_id.into()).await? {
            Some(HeldTopic::GroupChat(_)) => (true, None),
            Some(HeldTopic::DirectChat(space)) => {
                (false, self.projection.accepted_contact_in(space).await?)
            }
            _ => (false, None),
        };

        let mut acks = BTreeMap::new();
        for (author, acked) in delta {
            let visible = is_group_chat
                || contact
                    .as_ref()
                    .is_some_and(|contact| contact.peer() == author);
            if visible && !self.projection.is_author_blocked(&author).await? {
                acks.insert(author, acked);
            }
        }

        if acks.is_empty() {
            return Ok(());
        }

        tracing::debug!(chat_id = ?TopicId::from(chat_id).aliased(), entries = acks.len(), "publishing message ack");
        self.publish(
            chat_id,
            Payload::Chat(ChatPayload::MessageAck { acks }),
            None,
        )
        .await?;
        Ok(())
    }

    /// Publish ack deltas for every chat topic with recorded log heads. Run
    /// once at startup: it covers acks lost to a crash between processing an
    /// operation and the debounced publish, and is a no-op otherwise.
    async fn reconcile_all_ack_topics(&self) {
        let topics = match self.projection.ack_topic_ids().await {
            Ok(topics) => topics,
            Err(err) => {
                tracing::warn!(?err, "failed to enumerate ack topics");
                return;
            }
        };
        for topic in topics {
            let chat_id = ChatId::from_topic_id(topic);
            if let Err(err) = self.publish_ack_delta(chat_id).await {
                tracing::warn!(?err, topic = ?topic.aliased(), "startup ack reconciliation failed");
            }
        }
    }
}

/// Spawn the debounced [`ChatPayload::MessageAck`] writer: one startup
/// reconciliation pass, then, `debounce` after each wake from
/// [`Node::mark_ack_topic_dirty`], an ack delta for every dirty topic.
/// Runs apart from the application processor task because publishing awaits it.
pub(super) fn spawn_message_ack_task(
    node: Node,
    debounce: std::time::Duration,
    trigger: Arc<Notify>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        node.reconcile_all_ack_topics().await;
        loop {
            trigger.notified().await;
            // Debounce: let a burst of incoming operations (a sync round, a
            // mailbox poll) settle so one ack covers all of it.
            tokio::time::sleep(debounce).await;
            let topics: Vec<ChatId> = {
                let mut dirty = node
                    .dirty_ack_topics
                    .lock()
                    .expect("dirty_ack_topics lock poisoned");
                dirty.drain().collect()
            };
            for chat_id in topics {
                if let Err(err) = node.publish_ack_delta(chat_id).await {
                    tracing::warn!(?err, "failed to publish message ack");
                }
            }
        }
    })
}
