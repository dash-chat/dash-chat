//! Simulate a node's user interaction.

use std::time::Duration;

use aliased::Aliasing;
use anyhow::Context;

use super::*;
use crate::stores::HeldTopic;
use crate::*;

#[derive(derive_more::Deref, derive_more::From)]
pub struct Behavior {
    #[deref]
    node: TestNode,
}

impl Behavior {
    pub fn new(node: TestNode) -> Self {
        Self { node }
    }

    /// Simulate sending a contact a QR code and them using it to add me as a contact,
    /// and sending me an Inbox message with their contact info so I can add them too.
    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.node.device_id().aliased())))]
    pub async fn initiate_and_establish_contact(&mut self, other: &TestNode) -> anyhow::Result<()> {
        let qr = self.create_add_contact_qr_code().await?;
        other.add_contact(qr).await?;
        self.accept_contact_request(Some(other.agent_id())).await?;

        // The scanner records the contact asynchronously when it receives our
        // ack (it learns our agent_id only then), so wait for it to land before
        // returning a fully-established mutual contact.
        let me = self.node.agent_id();
        PollConfig::seconds(30)
            .wait_for(|| async {
                if other.get_contacts().await?.contains(&me) {
                    Ok(())
                } else {
                    Err(anyhow::anyhow!(
                        "scanner did not record the contact in time"
                    ))
                }
            })
            .await?;
        self.settle_direct_chat(other).await
    }

    /// Becoming contacts makes each side publish into the chat on its own: a
    /// profile, then acks of what the other wrote. Wait until that is done on
    /// both sides, so it does not land in between what a test publishes.
    async fn settle_direct_chat(&self, other: &TestNode) -> anyhow::Result<()> {
        let chat: TopicId = self.node.direct_chat_with(other).await.into();
        let nodes = [&self.node, other];
        // A test may hold a node's acks back on purpose, with a debounce far
        // above the default. A loaded Windows runner takes over 15s for a
        // default one and the sync.
        let acks_promptly = |node: &TestNode| {
            node.config.enable_message_acks
                && node.config.message_ack_debounce < Duration::from_secs(5)
        };
        let poll = PollConfig {
            poll_interval: Duration::from_millis(1500),
            poll_timeout: Duration::from_secs(60),
        };
        poll.wait_for(|| async {
            let mut processed = vec![];
            for node in nodes {
                let unacked = node.projection.ack_delta(chat, node.device_id()).await?;
                anyhow::ensure!(
                    unacked.is_empty() || !acks_promptly(node),
                    "an ack is still to be published"
                );
                let ops = node.op_store.processed_ops.read().unwrap();
                processed.push(ops.get(&chat).cloned().unwrap_or_default());
            }
            anyhow::ensure!(processed[0] == processed[1], "the chat is still syncing");
            Ok(())
        })
        .await
    }

    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.node.device_id().aliased())))]
    pub async fn accept_next_contact(&self) -> anyhow::Result<AgentId> {
        self.accept_contact_request(None).await
    }

    /// `from` accepts only a request from the given agent.
    /// If None, accept any contact request.
    async fn accept_contact_request(&self, from: Option<AgentId>) -> anyhow::Result<AgentId> {
        let mut watcher = self.watcher.lock().await;
        let agent_id = watcher
            .watch_mapped(Duration::from_secs(30), |n: &Notification| {
                let n = n.op()?;
                tracing::debug!(
                    hash = ?n.header.hash(),
                    "checking for contact invitation"
                );
                let Some(InboxPlaintext::ContactRequest { agent_id, .. }) =
                    self.node.inbox_message(n)
                else {
                    return None;
                };
                if from.is_some_and(|from| from != agent_id) {
                    return None;
                }
                Some(agent_id)
            })
            .await
            .context("no contact invitation found")?;

        self.node.accept_contact(agent_id).await?;

        Ok(agent_id)
    }

    #[cfg_attr(feature = "instrument", tracing::instrument(skip_all, fields(me = ?self.node.device_id().aliased())))]
    pub async fn accept_next_group_invitation(&self) -> anyhow::Result<ChatId> {
        let (direct_chat, chat_id) = self
            .watcher
            .lock()
            .await
            .watch_mapped(Duration::from_secs(15), |n: &Notification| {
                let n = n.op()?;
                tracing::debug!(
                    hash = ?n.header.hash(),
                    "checking for group invitation"
                );
                let Some(Payload::Chat(ChatPayload::JoinGroup { chat_id, .. })) = &n.payload else {
                    return None;
                };
                Some((n.topic, *chat_id))
            })
            .await
            .context("no group invitation found")?;

        tracing::info!(?chat_id, "accepted group invitation");
        let Some(HeldTopic::DirectChat(direct_chat)) =
            self.node.local_store.held_topic(direct_chat).await?
        else {
            anyhow::bail!("invited outside of a direct chat");
        };
        let invited_by = self
            .node
            .projection
            .accepted_contact_in(direct_chat)
            .await?
            .context("invited in a direct chat that is not accepted")?;
        self.node.join_chat_group(&invited_by, chat_id).await?;
        tracing::info!(?chat_id, "joined group");
        Ok(chat_id)
    }
}
