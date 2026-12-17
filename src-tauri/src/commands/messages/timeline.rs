//! The order a chat's messages, and what else it shows among them, are
//! displayed in.

use dashchat_node::{DeviceId, OpReference};
use p2panda::Hash;
use serde::{Deserialize, Serialize};

use super::chat_ops::OtherEntry;
use super::conversation::Conversation;

/// Where an entry sits in the timeline. Compares as the entries are displayed.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SortKey(String);

impl SortKey {
    /// `lamport` is the entry's own, or for an entry without one the highest
    /// among the entries timestamped at or before it.
    pub fn new(lamport: u64, timestamp: u64, author: DeviceId, op_hash: Hash) -> Self {
        Self(format!("{lamport:020}-{timestamp:020}-{author}-{op_hash}"))
    }
}

/// What a timeline entry goes by: a message by its id, anything else by the
/// hash of its operation, which has no reference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
pub enum EntryId {
    Message(OpReference),
    Other(Hash),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineEntry {
    #[serde(flatten)]
    pub id: EntryId,
    pub key: SortKey,
}

/// The entries of a timeline whose keys are in `[from, to)`. No `from` means
/// the timeline has nothing older, no `to` that the page is open towards
/// whatever comes next.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TimelinePage {
    pub from: Option<SortKey>,
    pub to: Option<SortKey>,
    pub entries: Vec<TimelineEntry>,
}

struct Orderable {
    id: EntryId,
    op_hash: Hash,
    timestamp: u64,
    lamport: u64,
    author: DeviceId,
}

pub struct Timeline {
    entries: Vec<TimelineEntry>,
}

impl Timeline {
    pub fn of(conversation: &Conversation, others: &[OtherEntry]) -> Self {
        let mut orderables: Vec<Orderable> = conversation
            .messages()
            .map(|placed| Orderable {
                id: EntryId::Message(placed.message.id.clone()),
                op_hash: placed.hash,
                timestamp: placed.message.sent_at,
                lamport: placed.lamport,
                author: placed.message.author,
            })
            .chain(others.iter().map(|other| Orderable {
                id: EntryId::Other(other.hash),
                op_hash: other.hash,
                timestamp: other.timestamp,
                lamport: 0,
                author: other.author,
            }))
            .collect();
        orderables.sort_by_key(|entry| (entry.timestamp, entry.author));

        // An entry without a lamport takes the highest among the entries
        // timestamped at or before it, which keeps it at its wall-clock place
        // within the lamport sequence.
        let mut highest_lamport = 0;
        let mut entries: Vec<TimelineEntry> = orderables
            .into_iter()
            .map(|entry| {
                highest_lamport = highest_lamport.max(entry.lamport);
                let lamport = if entry.lamport > 0 {
                    entry.lamport
                } else {
                    highest_lamport
                };
                TimelineEntry {
                    key: SortKey::new(lamport, entry.timestamp, entry.author, entry.op_hash),
                    id: entry.id,
                }
            })
            .collect();
        entries.sort_by(|a, b| a.key.cmp(&b.key));
        Self { entries }
    }

    /// The newest `limit` entries before `to`, or every entry in `[from, to)`
    /// when `from` is given.
    pub fn page(&self, from: Option<&SortKey>, to: Option<&SortKey>, limit: usize) -> TimelinePage {
        let before_to = self
            .entries
            .partition_point(|entry| to.is_none_or(|to| &entry.key < to));
        let start = match from {
            Some(from) => self.entries.partition_point(|entry| &entry.key < from),
            None => before_to.saturating_sub(limit),
        };
        let entries = self.entries[start.min(before_to)..before_to].to_vec();
        let has_older = start > 0;
        TimelinePage {
            from: match (has_older, from) {
                (false, _) => None,
                (true, Some(from)) => Some(from.clone()),
                (true, None) => entries.first().map(|entry| entry.key.clone()),
            },
            to: to.cloned(),
            entries,
        }
    }

    /// Oldest first.
    pub fn entries(&self) -> &[TimelineEntry] {
        &self.entries
    }

    pub fn entry_of(&self, id: &EntryId) -> Option<&TimelineEntry> {
        self.entries.iter().find(|entry| &entry.id == id)
    }

    /// The messages whose text holds `query`, whatever its case, oldest first.
    pub fn search(&self, conversation: &Conversation, query: &str) -> Vec<OpReference> {
        let query = query.to_lowercase();
        let holds_query = |id: &OpReference| {
            conversation
                .message(id)
                .and_then(|placed| placed.message.state.content())
                .is_some_and(|content| content.text.to_lowercase().contains(&query))
        };
        self.entries
            .iter()
            .filter_map(|entry| match &entry.id {
                EntryId::Message(id) if holds_query(id) => Some(id.clone()),
                _ => None,
            })
            .collect()
    }
}
