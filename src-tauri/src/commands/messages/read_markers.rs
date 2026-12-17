//! How far into each author's messages in a chat we have read.

use std::collections::{BTreeMap, HashSet};

use dashchat_node::{DeviceId, OpReference};
use serde::Serialize;

use super::conversation::{Conversation, PlacedMessage};
use super::timeline::{EntryId, Timeline, TimelineEntry};

/// The newest of an author's messages that we have read. There is none for an
/// author we have read nothing from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadMarker {
    pub author: DeviceId,
    pub up_to: OpReference,
}

/// The messages among `entries` that `me` did not write, in their order.
fn of_others<'a>(
    entries: &'a [TimelineEntry],
    conversation: &'a Conversation,
    me: DeviceId,
) -> impl Iterator<Item = &'a PlacedMessage> {
    entries
        .iter()
        .filter_map(|entry| match &entry.id {
            EntryId::Message(id) => conversation.message(id),
            EntryId::Other(_) => None,
        })
        .filter(move |placed| placed.message.author != me)
}

pub fn of(
    timeline: &Timeline,
    conversation: &Conversation,
    read: &HashSet<OpReference>,
    me: DeviceId,
) -> Vec<ReadMarker> {
    let newest_read: BTreeMap<DeviceId, OpReference> =
        of_others(timeline.entries(), conversation, me)
            .filter(|placed| read.contains(&placed.message.id))
            .map(|placed| (placed.message.author, placed.message.id.clone()))
            .collect();
    newest_read
        .into_iter()
        .map(|(author, up_to)| ReadMarker { author, up_to })
        .collect()
}

/// The unread messages that reading `messages` reads: reading a message is
/// having read every message before it in the timeline.
pub fn read_along_with<'a>(
    timeline: &'a Timeline,
    conversation: &'a Conversation,
    read: &HashSet<OpReference>,
    me: DeviceId,
    messages: &[OpReference],
) -> Vec<&'a PlacedMessage> {
    let newest = timeline
        .entries()
        .iter()
        .rposition(|entry| matches!(&entry.id, EntryId::Message(id) if messages.contains(id)));
    let Some(newest) = newest else {
        return vec![];
    };
    of_others(&timeline.entries()[..=newest], conversation, me)
        .filter(|placed| !read.contains(&placed.message.id))
        .collect()
}
