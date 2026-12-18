//! What a group chat shows, its messages and its control events, in pages
//! from the newest back.

use dashchat_node::{AsBody, ChatId, ChatPayload, DeviceId, Node, Payload};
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
}

/// Entries that follow one another in a chat, oldest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelinePage {
    entries: Vec<TimelineEntry>,
    has_older: bool,
}

/// An entry with what places it among the others.
struct Placed {
    entry: TimelineEntry,
    /// 0 for an entry whose operation carries none.
    lamport: u64,
    /// Milliseconds since the UNIX epoch.
    timestamp: u64,
    author: DeviceId,
}

/// The entries as the chat displays them: by lamport first, so that a reply
/// never comes before what it answers when the authors' clocks disagree. An
/// entry without a lamport takes the highest among those timestamped at or
/// before it, which keeps it at its wall-clock place.
fn in_display_order(mut placed: Vec<Placed>) -> Vec<TimelineEntry> {
    placed.sort_by_key(|entry| (entry.timestamp, entry.author));
    let mut highest_lamport = 0;
    for entry in &mut placed {
        highest_lamport = highest_lamport.max(entry.lamport);
        if entry.lamport == 0 {
            entry.lamport = highest_lamport;
        }
    }
    placed.sort_by_key(|entry| (entry.lamport, entry.timestamp, entry.author));
    placed.into_iter().map(|placed| placed.entry).collect()
}

/// The `limit` of `entries`, which are in display order, right before the
/// entry `before`: the newest ones without it.
fn page_before(entries: &[TimelineEntry], before: Option<Hash>, limit: usize) -> TimelinePage {
    let end = before
        .and_then(|before| entries.iter().position(|entry| entry.hash == before))
        .unwrap_or(entries.len());
    let start = end.saturating_sub(limit);
    TimelinePage {
        entries: entries[start..end].to_vec(),
        has_older: start > 0,
    }
}

fn millis(timestamp: p2panda_core::Timestamp) -> u64 {
    let micros: u64 = timestamp.into();
    micros / 1_000
}

async fn messages_of(node: &Node, chat_id: ChatId) -> anyhow::Result<Vec<Placed>> {
    let log_id = node.app_message_log_id(chat_id.into()).await?;
    let mut messages = Vec::new();
    for author in node.op_store.get_authors(log_id).await? {
        for op in node.op_store.get_log(&author, &log_id, None).await? {
            let Some(body) = op.body.as_ref().ok().and_then(Option::as_ref) else {
                continue;
            };
            if let Ok(Payload::Chat(ChatPayload::Message(message))) = Payload::try_from_body(body) {
                messages.push(Placed {
                    entry: TimelineEntry {
                        kind: EntryKind::Message,
                        hash: op.hash,
                    },
                    lamport: message.lamport,
                    timestamp: millis(op.header.extensions.timestamp()),
                    author: DeviceId::from(op.header.verifying_key),
                });
            }
        }
    }
    Ok(messages)
}

async fn control_events_of(node: &Node, chat_id: ChatId) -> anyhow::Result<Vec<Placed>> {
    let control_ops = node.get_group_control_ops(chat_id).await?;
    Ok(control_ops
        .iter()
        .map(|op| Placed {
            entry: TimelineEntry {
                kind: EntryKind::Control,
                hash: op.hash,
            },
            lamport: 0,
            timestamp: millis(op.header.extensions.timestamp()),
            author: DeviceId::from(op.header.verifying_key),
        })
        .collect())
}

/// The `limit` entries of the group chat's timeline right before the entry
/// `before`, or its newest ones without it.
#[tauri::command]
pub async fn get_timeline_page(
    chat_id: ChatId,
    before: Option<Hash>,
    limit: usize,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<TimelinePage, String> {
    let node = app_node_manager.get().await?;
    let read = async {
        let mut placed = messages_of(&node, chat_id).await?;
        placed.extend(control_events_of(&node, chat_id).await?);
        anyhow::Ok(in_display_order(placed))
    };
    let entries = read
        .await
        .map_err(|e| format!("Failed to read the chat's timeline: {e:?}"))?;
    Ok(page_before(&entries, before, limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: EntryKind, name: &str) -> TimelineEntry {
        TimelineEntry {
            kind,
            hash: Hash::digest(name),
        }
    }

    fn placed(kind: EntryKind, name: &str, lamport: u64, timestamp: u64) -> Placed {
        Placed {
            entry: entry(kind, name),
            lamport,
            timestamp,
            author: DeviceId::from(p2panda_core::SigningKey::from_bytes(&[7; 32]).verifying_key()),
        }
    }

    #[test]
    fn a_control_event_sits_at_its_wall_clock_place_among_the_messages() {
        let ordered = in_display_order(vec![
            placed(EntryKind::Message, "reply", 2, 10),
            placed(EntryKind::Control, "member added", 0, 25),
            placed(EntryKind::Message, "question", 1, 20),
            placed(EntryKind::Message, "later", 3, 30),
        ]);

        assert_eq!(
            ordered,
            [
                entry(EntryKind::Message, "question"),
                entry(EntryKind::Message, "reply"),
                entry(EntryKind::Control, "member added"),
                entry(EntryKind::Message, "later"),
            ]
        );
    }

    #[test]
    fn pages_tile_the_timeline_from_the_newest_back() {
        let entries: Vec<TimelineEntry> = ["a", "b", "c", "d", "e"]
            .iter()
            .map(|name| entry(EntryKind::Message, name))
            .collect();

        let newest = page_before(&entries, None, 2);
        assert_eq!(newest.entries, entries[3..]);
        assert!(newest.has_older);

        let older = page_before(&entries, Some(newest.entries[0].hash), 2);
        assert_eq!(older.entries, entries[1..3]);
        assert!(older.has_older);

        let oldest = page_before(&entries, Some(older.entries[0].hash), 2);
        assert_eq!(oldest.entries, entries[..1]);
        assert!(!oldest.has_older);
    }
}
