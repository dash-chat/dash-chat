//! A group chat's messages in pages, from the newest back.

use dashchat_node::{AsBody, ChatId, ChatPayload, Node, Payload};
use p2panda_core::Hash;
use serde::Serialize;
use tauri::State;

use crate::node::AppNodeManager;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PagedMessage {
    hash: Hash,
    /// Milliseconds since the UNIX epoch.
    timestamp: u64,
}

/// Messages that follow one another in a chat, oldest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessagePage {
    messages: Vec<PagedMessage>,
    has_older: bool,
}

/// The newest `limit` of `messages` written before `before`, and with them
/// the ones written at the same millisecond as the oldest of them: a page
/// ends between two timestamps, which is what the next one is asked by.
fn page_before(mut messages: Vec<PagedMessage>, before: Option<u64>, limit: usize) -> MessagePage {
    messages.retain(|message| before.is_none_or(|before| message.timestamp < before));
    messages.sort_by_key(|message| (message.timestamp, message.hash));
    let mut start = messages.len().saturating_sub(limit);
    while start > 0 && messages[start - 1].timestamp == messages[start].timestamp {
        start -= 1;
    }
    MessagePage {
        has_older: start > 0,
        messages: messages.split_off(start),
    }
}

async fn messages_of(node: &Node, chat_id: ChatId) -> anyhow::Result<Vec<PagedMessage>> {
    let log_id = node.app_message_log_id(chat_id.into()).await?;
    let mut messages = Vec::new();
    for author in node.op_store.get_authors(log_id).await? {
        for op in node.op_store.get_log(&author, &log_id, None).await? {
            let Some(body) = op.body.as_ref().ok().and_then(Option::as_ref) else {
                continue;
            };
            if let Ok(Payload::Chat(ChatPayload::Message(_))) = Payload::try_from_body(body) {
                let micros: u64 = op.header.extensions.timestamp().into();
                messages.push(PagedMessage {
                    hash: op.hash,
                    timestamp: micros / 1_000,
                });
            }
        }
    }
    Ok(messages)
}

/// The newest `limit` messages of the group chat written before `before`, in
/// milliseconds since the UNIX epoch, or its newest ones without it.
#[tauri::command]
pub async fn get_message_page(
    chat_id: ChatId,
    before: Option<u64>,
    limit: usize,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<MessagePage, String> {
    let node = app_node_manager.get().await?;
    let messages = messages_of(&node, chat_id)
        .await
        .map_err(|e| format!("Failed to read the chat's messages: {e:?}"))?;
    Ok(page_before(messages, before, limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written_at(timestamps: &[u64]) -> Vec<PagedMessage> {
        timestamps
            .iter()
            .enumerate()
            .map(|(i, timestamp)| PagedMessage {
                hash: Hash::digest([i as u8]),
                timestamp: *timestamp,
            })
            .collect()
    }

    fn timestamps(page: &MessagePage) -> Vec<u64> {
        page.messages
            .iter()
            .map(|message| message.timestamp)
            .collect()
    }

    #[test]
    fn pages_tile_the_messages_from_the_newest_back() {
        let messages = written_at(&[50, 10, 40, 20, 30]);

        let newest = page_before(messages.clone(), None, 2);
        assert_eq!(timestamps(&newest), [40, 50]);
        assert!(newest.has_older);

        let older = page_before(messages.clone(), Some(40), 2);
        assert_eq!(timestamps(&older), [20, 30]);
        assert!(older.has_older);

        let oldest = page_before(messages, Some(20), 2);
        assert_eq!(timestamps(&oldest), [10]);
        assert!(!oldest.has_older);
    }

    #[test]
    fn a_page_holds_every_message_written_when_its_oldest_was() {
        let page = page_before(written_at(&[10, 20, 20, 30]), None, 2);

        assert_eq!(timestamps(&page), [20, 20, 30]);
        assert!(page.has_older);
    }
}
