//! What a group chat shows, its messages and its control events, in the
//! order they were written and in pages from the newest back.

use dashchat_node::{AsBody, ChatId, ChatPayload, Node, Payload};
use p2panda_core::Hash;
use serde::Serialize;
use tauri::State;

use crate::node::AppNodeManager;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    Message,
    Control,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TimelineEntry {
    kind: EntryKind,
    hash: Hash,
    /// Milliseconds since the UNIX epoch.
    timestamp: u64,
}

/// Entries that follow one another in a chat, oldest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelinePage {
    entries: Vec<TimelineEntry>,
    has_older: bool,
}

/// The newest `limit` of `entries` written before `before`, and with them
/// the ones written at the same millisecond as the oldest of them: a page
/// ends between two timestamps, which is what the next one is asked by.
fn page_before(mut entries: Vec<TimelineEntry>, before: Option<u64>, limit: usize) -> TimelinePage {
    entries.retain(|entry| before.is_none_or(|before| entry.timestamp < before));
    entries.sort_by_key(|entry| (entry.timestamp, entry.hash));
    let mut start = entries.len().saturating_sub(limit);
    while start > 0 && entries[start - 1].timestamp == entries[start].timestamp {
        start -= 1;
    }
    TimelinePage {
        has_older: start > 0,
        entries: entries.split_off(start),
    }
}

fn millis(timestamp: p2panda_core::Timestamp) -> u64 {
    let micros: u64 = timestamp.into();
    micros / 1_000
}

async fn messages_of(node: &Node, chat_id: ChatId) -> anyhow::Result<Vec<TimelineEntry>> {
    let log_id = node.app_message_log_id(chat_id.into()).await?;
    let mut messages = Vec::new();
    for author in node.op_store.get_authors(log_id).await? {
        for op in node.op_store.get_log(&author, &log_id, None).await? {
            let Some(body) = op.body.as_ref().ok().and_then(Option::as_ref) else {
                continue;
            };
            if let Ok(Payload::Chat(ChatPayload::Message(_))) = Payload::try_from_body(body) {
                messages.push(TimelineEntry {
                    kind: EntryKind::Message,
                    hash: op.hash,
                    timestamp: millis(op.header.extensions.timestamp()),
                });
            }
        }
    }
    Ok(messages)
}

async fn control_events_of(node: &Node, chat_id: ChatId) -> anyhow::Result<Vec<TimelineEntry>> {
    let control_ops = node.get_group_control_ops(chat_id).await?;
    Ok(control_ops
        .iter()
        .map(|op| TimelineEntry {
            kind: EntryKind::Control,
            hash: op.hash,
            timestamp: millis(op.header.extensions.timestamp()),
        })
        .collect())
}

/// The newest `limit` entries of the group chat's timeline written before
/// `before`, in milliseconds since the UNIX epoch, or its newest ones without
/// it.
#[tauri::command]
pub async fn get_timeline_page(
    chat_id: ChatId,
    before: Option<u64>,
    limit: usize,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<TimelinePage, String> {
    let node = app_node_manager.get().await?;
    let read = async {
        let mut entries = messages_of(&node, chat_id).await?;
        entries.extend(control_events_of(&node, chat_id).await?);
        anyhow::Ok(entries)
    };
    let entries = read
        .await
        .map_err(|e| format!("Failed to read the chat's timeline: {e:?}"))?;
    Ok(page_before(entries, before, limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written_at(timestamps: &[u64]) -> Vec<TimelineEntry> {
        timestamps
            .iter()
            .enumerate()
            .map(|(i, timestamp)| TimelineEntry {
                kind: if i % 2 == 0 {
                    EntryKind::Message
                } else {
                    EntryKind::Control
                },
                hash: Hash::digest([i as u8]),
                timestamp: *timestamp,
            })
            .collect()
    }

    fn timestamps(page: &TimelinePage) -> Vec<u64> {
        page.entries.iter().map(|entry| entry.timestamp).collect()
    }

    #[test]
    fn pages_tile_the_timeline_from_the_newest_back() {
        let entries = written_at(&[50, 10, 40, 20, 30]);

        let newest = page_before(entries.clone(), None, 2);
        assert_eq!(timestamps(&newest), [40, 50]);
        assert!(newest.has_older);

        let older = page_before(entries.clone(), Some(40), 2);
        assert_eq!(timestamps(&older), [20, 30]);
        assert!(older.has_older);

        let oldest = page_before(entries, Some(20), 2);
        assert_eq!(timestamps(&oldest), [10]);
        assert!(!oldest.has_older);
    }

    #[test]
    fn a_page_holds_every_entry_written_when_its_oldest_was() {
        let page = page_before(written_at(&[10, 20, 20, 30]), None, 2);

        assert_eq!(timestamps(&page), [20, 20, 30]);
        assert!(page.has_older);
    }
}
