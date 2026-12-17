//! What the frontend is told about a chat's messages as they change. Emitted
//! the way the node's system notifications are.

use std::collections::{BTreeMap, HashMap, HashSet};

use async_stream::stream;
use dashchat_node::{
    AckedOp, AgentId, ChatId, ChatPayload, ChatRef, DeviceGroupPayload, DeviceId, Log, Node,
    OpNotification, OpReference, Payload, SeqNum, TopicId,
};
use futures::future::select_all;
use futures::{FutureExt, Stream};
use serde::Serialize;

use super::conversation::{self, MessageState};
use super::timeline::{EntryId, SortKey, Timeline, TimelineEntry};
use super::{chat_ops, delivery_markers, read_markers};
use crate::node::FrontendTopic;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", content = "payload")]
pub enum MessageEvent {
    #[serde(rename = "MessageCreated")]
    Created {
        chat_id: FrontendTopic,
        entry: TimelineEntry,
    },
    #[serde(rename = "MessageEdited")]
    Edited {
        chat_id: FrontendTopic,
        id: OpReference,
    },
    /// No `emoji` takes the agent's reaction back.
    #[serde(rename = "MessageReacted")]
    Reacted {
        chat_id: FrontendTopic,
        id: OpReference,
        agent: AgentId,
        emoji: Option<String>,
    },
    #[serde(rename = "MessageDeletedForEveryone")]
    DeletedForEveryone {
        chat_id: FrontendTopic,
        id: OpReference,
    },
    #[serde(rename = "MessageDeletedForMe")]
    DeletedForMe {
        chat_id: FrontendTopic,
        id: OpReference,
    },
    /// The messages from `author`, up to `up_to`, reached a hub.
    #[serde(rename = "MessagesReachedHub")]
    ReachedHub {
        chat_id: FrontendTopic,
        author: DeviceId,
        up_to: OpReference,
    },
    /// The messages from `author`, up to `up_to`, reached another member.
    #[serde(rename = "MessagesDelivered")]
    Delivered {
        chat_id: FrontendTopic,
        author: DeviceId,
        up_to: OpReference,
    },
    /// We have read the messages from `author` up to `up_to`.
    #[serde(rename = "MessagesRead")]
    Read {
        chat_id: FrontendTopic,
        author: DeviceId,
        up_to: OpReference,
    },
}

/// `None` for a message the timeline does not show.
async fn created_entry(
    node: &Node,
    chat: ChatId,
    operation: &OpNotification,
    lamport: u64,
) -> anyhow::Result<Option<TimelineEntry>> {
    let Some(reference) = operation.reference.clone() else {
        return Ok(None);
    };
    let id = EntryId::Message(reference);
    // Only a message without a lamport is placed by the entries around it.
    if lamport > 0 {
        let header = &operation.header;
        let key = SortKey::new(
            lamport,
            header.extensions.timestamp().into(),
            DeviceId::from(header.verifying_key),
            header.hash(),
        );
        return Ok(Some(TimelineEntry { id, key }));
    }
    let chat_ops = chat_ops::load(node, chat).await?;
    let timeline = Timeline::of(&conversation::of(&chat_ops), &chat_ops.others);
    Ok(timeline.entry_of(&id).cloned())
}

async fn of_chat_payload(
    node: &Node,
    chat: ChatId,
    operation: &OpNotification,
    payload: &ChatPayload,
) -> anyhow::Result<Option<MessageEvent>> {
    let chat_id = FrontendTopic::of(node, chat.into()).await?;
    Ok(match payload {
        ChatPayload::Message(message) => created_entry(node, chat, operation, message.lamport)
            .await?
            .map(|entry| MessageEvent::Created { chat_id, entry }),
        ChatPayload::Reaction(reaction) => {
            let author = DeviceId::from(operation.header.verifying_key);
            let agent = if author == node.device_id() {
                Some(node.agent_id())
            } else {
                node.lookup_contact(author).await?
            };
            agent.map(|agent| MessageEvent::Reacted {
                chat_id,
                id: reaction.target.clone(),
                agent,
                emoji: reaction.emoji.clone(),
            })
        }
        ChatPayload::EditMessage { .. } => {
            let conversation = conversation::of(&chat_ops::load(node, chat).await?);
            operation
                .reference
                .as_ref()
                .and_then(|version| conversation.message_of_version(version))
                .map(|id| MessageEvent::Edited {
                    chat_id,
                    id: id.clone(),
                })
        }
        ChatPayload::DeleteMessage { targets } => {
            let conversation = conversation::of(&chat_ops::load(node, chat).await?);
            targets
                .iter()
                .filter_map(|target| conversation.message(target))
                .find(|placed| placed.message.state == MessageState::DeletedForEveryone)
                .map(|placed| MessageEvent::DeletedForEveryone {
                    chat_id,
                    id: placed.message.id.clone(),
                })
        }
        _ => None,
    })
}

pub async fn of_operation(
    node: &Node,
    operation: &OpNotification,
) -> anyhow::Result<Option<MessageEvent>> {
    match &operation.payload {
        Some(Payload::Chat(payload)) => {
            let chat = ChatId::from_topic_id(operation.topic);
            of_chat_payload(node, chat, operation, payload).await
        }
        Some(Payload::DeviceGroup(DeviceGroupPayload::DeleteForMe(delete))) => {
            Ok(Some(MessageEvent::DeletedForMe {
                chat_id: FrontendTopic(delete.chat),
                id: delete.message.clone(),
            }))
        }
        _ => Ok(None),
    }
}

/// How far we have read into the messages of each author that `operation`, if
/// it marks messages as read, names a message of.
pub async fn of_reading(
    node: &Node,
    operation: &OpNotification,
) -> anyhow::Result<Vec<MessageEvent>> {
    let Some(Payload::DeviceGroup(DeviceGroupPayload::ReadMessages(reading))) = &operation.payload
    else {
        return Ok(vec![]);
    };
    let chat_id = node.chat_id_of(reading.chat).await?;
    let chat_ops = chat_ops::load(node, chat_id).await?;
    let conversation = conversation::of(&chat_ops);
    let timeline = Timeline::of(&conversation, &chat_ops.others);
    let authors: HashSet<DeviceId> = reading
        .messages
        .iter()
        .filter_map(|id| conversation.message(id))
        .map(|placed| placed.message.author)
        .collect();
    Ok(
        read_markers::of(&timeline, &conversation, &chat_ops.read, node.device_id())
            .into_iter()
            .filter(|marker| authors.contains(&marker.author))
            .map(|marker| MessageEvent::Read {
                chat_id: FrontendTopic(reading.chat),
                author: marker.author,
                up_to: marker.up_to,
            })
            .collect(),
    )
}

/// What new acknowledgements in `chat`, of the logs of `acks`' authors, say
/// was delivered.
pub async fn of_acks(
    node: &Node,
    chat: ChatRef,
    acks: &BTreeMap<DeviceId, AckedOp>,
) -> anyhow::Result<Vec<MessageEvent>> {
    let chat_id = node.chat_id_of(chat).await?;
    let conversation = conversation::of(&chat_ops::load(node, chat_id).await?);
    let mut events = Vec::new();
    for author in acks.keys() {
        let delivery = delivery_markers::of(node, chat_id, &conversation, *author).await?;
        events.extend(delivery.delivered.map(|up_to| MessageEvent::Delivered {
            chat_id: FrontendTopic(chat),
            author: *author,
            up_to,
        }));
    }
    Ok(events)
}

/// The chat whose messages `log`, held under `topic` by a hub, is of.
async fn chat_of_log(node: &Node, topic: TopicId, log: Log) -> anyhow::Result<Option<ChatRef>> {
    for peer in node.projection.preaccept_peers().await? {
        let logs = node.projection.preaccept_logs_with(peer).await?;
        if logs
            .iter()
            .any(|preaccept| preaccept.log_id() == log.log_id)
        {
            return Ok(Some(ChatRef::Direct(peer)));
        }
    }
    let chat = ChatId::from_topic_id(topic);
    let is_chat = node.projection.is_group_chat(chat).await?
        || node.projection.direct_chat_peer(chat).await?.is_some();
    if !is_chat {
        return Ok(None);
    }
    Ok(Some(node.chat_ref(topic).await?))
}

async fn reached_hub(
    node: &Node,
    topic: TopicId,
    log: Log,
) -> anyhow::Result<Option<MessageEvent>> {
    let Some(chat) = chat_of_log(node, topic, log).await? else {
        return Ok(None);
    };
    let chat_id = node.chat_id_of(chat).await?;
    let conversation = conversation::of(&chat_ops::load(node, chat_id).await?);
    let delivery = delivery_markers::of(node, chat_id, &conversation, log.author).await?;
    Ok(delivery.hub.map(|up_to| MessageEvent::ReachedHub {
        chat_id: FrontendTopic(chat),
        author: log.author,
        up_to,
    }))
}

/// What the hubs hold more of than the last time they were looked at, as the
/// messages that reached a hub with it.
pub fn of_hub_sync(node: Node) -> impl Stream<Item = MessageEvent> {
    stream! {
        let tracker = node.mailboxes.operation_tracker().clone();
        let mut hubs = tracker.all_mailbox_ids();
        let mut held: Option<HashMap<(TopicId, Log), SeqNum>> = None;
        loop {
            let hub_ids = hubs.borrow().clone();
            let mut states = Vec::new();
            for hub in hub_ids {
                if let Ok(state) = tracker.sync_state(&hub).await {
                    states.push(state);
                }
            }

            let mut held_now: HashMap<(TopicId, Log), SeqNum> = HashMap::new();
            for state in &states {
                for (topic, logs) in state.borrow().iter() {
                    for (log, seq) in logs {
                        let known = held_now.entry((*topic, *log)).or_insert(*seq);
                        *known = (*known).max(*seq);
                    }
                }
            }
            // What the hubs held before this started was told to nobody as news.
            if let Some(held_before) = &held {
                for ((topic, log), seq) in &held_now {
                    if held_before.get(&(*topic, *log)).is_some_and(|before| before >= seq) {
                        continue;
                    }
                    match reached_hub(&node, *topic, *log).await {
                        Ok(Some(event)) => yield event,
                        Ok(None) => {}
                        Err(err) => log::error!("Failed to tell what reached a hub: {err:?}"),
                    }
                }
            }
            held = Some(held_now);

            let mut changes = vec![hubs.changed().boxed()];
            changes.extend(states.iter_mut().map(|state| state.changed().boxed()));
            let (changed, which, _) = select_all(changes).await;
            let node_is_gone = which == 0 && changed.is_err();
            if node_is_gone {
                return;
            }
        }
    }
}
