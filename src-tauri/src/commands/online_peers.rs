use std::collections::BTreeSet;
use std::time::Duration;

use async_rx::StreamExt as _;
use async_stream::stream;
use dashchat_node::{DeviceId, Node, TopicId};
use futures::{Stream, StreamExt};
use tauri_plugin_subscriptions::subscription;

use crate::node::node_slot::node_stream;
use crate::node::FrontendTopic;

#[subscription]
pub fn subscribe_to_online_peers(
    topic_id: FrontendTopic,
) -> impl Stream<Item = BTreeSet<DeviceId>> {
    node_stream(move |node| online_devices(node, topic_id))
        .map(Option::unwrap_or_default)
        .dedup()
}

const MOVED_CHAT_POLL: Duration = Duration::from_secs(1);

/// Who is online in what the frontend named as `named`. A direct chat is
/// followed to its space once its contact request is accepted: the frontend
/// keeps naming it by the same id.
fn online_devices(
    node: Node,
    named: FrontendTopic,
) -> impl Stream<Item = BTreeSet<DeviceId>> + Send {
    stream! {
        loop {
            let Some(topic) = topic_of(&node, named).await else {
                return;
            };
            let devices = node.online_peers.devices(topic);
            futures::pin_mut!(devices);
            let moved = moved_from(&node, named, topic);
            futures::pin_mut!(moved);
            loop {
                tokio::select! {
                    online = devices.next() => match online {
                        Some(online) => yield online,
                        None => return,
                    },
                    _ = &mut moved => break,
                }
            }
        }
    }
}

async fn topic_of(node: &Node, named: FrontendTopic) -> Option<TopicId> {
    named
        .topic(node)
        .await
        .inspect_err(|err| log::error!("Failed to resolve the topic {named}: {err:?}"))
        .ok()
}

/// Resolves once `named` no longer leads to `topic`. Only a direct chat whose
/// contact request is pending can move, so nothing else is polled.
async fn moved_from(node: &Node, named: FrontendTopic, topic: TopicId) {
    if !is_pending_direct_chat(node, named).await {
        return std::future::pending().await;
    }
    while topic_of(node, named).await == Some(topic) {
        tokio::time::sleep(MOVED_CHAT_POLL).await;
    }
}

async fn is_pending_direct_chat(node: &Node, named: FrontendTopic) -> bool {
    match node.direct_chat_is_pending(named.0).await {
        Ok(pending) => pending,
        Err(err) => {
            log::error!("Failed to look up whether {named} is a pending direct chat: {err:?}");
            false
        }
    }
}
