//! How far an author's messages in a chat have got: to a hub, and to
//! another member.

use std::collections::HashMap;

use dashchat_node::{ChatId, DeviceId, Log, Node, OpReference, SeqNum};
use serde::Serialize;

use super::conversation::{Conversation, PlacedMessage};

/// The last of an author's messages in a chat to have reached each stage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeliveryMarkers {
    pub author: DeviceId,
    pub hub: Option<OpReference>,
    pub delivered: Option<OpReference>,
}

/// How far into each log some hub holds it.
async fn held_by_hubs(node: &Node) -> HashMap<Log, SeqNum> {
    let tracker = node.mailboxes.operation_tracker();
    let hubs = tracker.all_mailbox_ids().borrow().clone();
    let mut held: HashMap<Log, SeqNum> = HashMap::new();
    for hub in hubs {
        let Ok(state) = tracker.sync_state(&hub).await else {
            continue;
        };
        for logs in state.borrow().values() {
            for (log, seq) in logs {
                let known = held.entry(*log).or_insert(*seq);
                *known = (*known).max(*seq);
            }
        }
    }
    held
}

/// The newest of `messages`, which are of one author.
fn newest<'a>(messages: impl Iterator<Item = &'a PlacedMessage>) -> Option<OpReference> {
    messages
        .max_by_key(|placed| (!placed.preaccept, placed.message.sent_at, placed.seq_num))
        .map(|placed| placed.message.id.clone())
}

pub async fn of(
    node: &Node,
    chat_id: ChatId,
    conversation: &Conversation,
    author: DeviceId,
) -> anyhow::Result<DeliveryMarkers> {
    let chat_id = node.current_chat_id(chat_id).await?;
    let acked = node
        .projection
        .delivered_acks(chat_id.into())
        .await?
        .get(&author)
        .map(|acked| acked.seq);
    let held = held_by_hubs(node).await;
    let by_author = || {
        conversation
            .messages()
            .filter(|placed| placed.message.author == author)
    };
    Ok(DeliveryMarkers {
        author,
        hub: newest(by_author().filter(|placed| {
            held.get(&placed.log)
                .is_some_and(|held| placed.seq_num <= *held)
        })),
        // A message written before the chat's contact request was accepted is
        // acknowledged only once it is written again into the chat.
        delivered: newest(by_author().filter(|placed| {
            !placed.preaccept && acked.is_some_and(|acked| placed.seq_num <= acked)
        })),
    })
}
