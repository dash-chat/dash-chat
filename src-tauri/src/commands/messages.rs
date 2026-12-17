//! The messages of a chat as the frontend's query cache reads and changes
//! them, each named by its id rather than by the operation behind it.

mod chat_ops;
mod conversation;
mod delivery_markers;
mod events;
mod read_markers;
mod timeline;
mod visibility;

#[cfg(test)]
mod tests;

use std::collections::HashSet;

use dashchat_node::{DeviceId, Node, OpReference, OutgoingMedia};
use p2panda::Hash;
use tauri::State;

use crate::node::{AppNodeManager, FrontendTopic};

use conversation::{Conversation, Message, Version};
use delivery_markers::DeliveryMarkers;
pub use events::{of_acks, of_hub_sync, of_operation, of_reading, MessageEvent};
use read_markers::ReadMarker;
use timeline::{EntryId, SortKey, Timeline, TimelineEntry, TimelinePage};

struct Chat {
    id: dashchat_node::ChatId,
    conversation: Conversation,
    timeline: Timeline,
    /// The messages we marked as read.
    read: HashSet<OpReference>,
}

async fn read(node: &Node, chat_id: FrontendTopic) -> Result<Chat, String> {
    let id = node
        .chat_id_of(chat_id.0)
        .await
        .map_err(|err| format!("Failed to resolve the chat: {err:?}"))?;
    let chat_ops = chat_ops::load(node, id)
        .await
        .map_err(|err| format!("Failed to read the chat's operations: {err:?}"))?;
    let conversation = conversation::of(&chat_ops);
    let timeline = Timeline::of(&conversation, &chat_ops.others);
    Ok(Chat {
        id,
        conversation,
        timeline,
        read: chat_ops.read,
    })
}

/// The newest `limit` entries of a chat's timeline before `to`, or every
/// entry in `[from, to)` when `from` is given.
#[tauri::command]
pub async fn get_timeline_page(
    chat_id: FrontendTopic,
    from: Option<SortKey>,
    to: Option<SortKey>,
    limit: usize,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<TimelinePage, String> {
    let node = app_node_manager.get().await?;
    let chat = read(&node, chat_id).await?;
    Ok(chat.timeline.page(from.as_ref(), to.as_ref(), limit))
}

/// The messages among `message_ids` that the chat has.
#[tauri::command]
pub async fn get_messages(
    chat_id: FrontendTopic,
    message_ids: Vec<OpReference>,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Vec<Message>, String> {
    let node = app_node_manager.get().await?;
    let chat = read(&node, chat_id).await?;
    Ok(message_ids
        .iter()
        .filter_map(|id| chat.conversation.message(id))
        .map(|placed| placed.message.clone())
        .collect())
}

/// The versions among `version_ids` that the chat's messages went through.
#[tauri::command]
pub async fn get_versions(
    chat_id: FrontendTopic,
    version_ids: Vec<OpReference>,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Vec<Version>, String> {
    let node = app_node_manager.get().await?;
    let chat = read(&node, chat_id).await?;
    Ok(version_ids
        .iter()
        .filter_map(|id| chat.conversation.version(id).cloned())
        .collect())
}

/// The messages of the chat whose text holds `query`, whatever its case,
/// oldest first.
#[tauri::command]
pub async fn search_messages(
    chat_id: FrontendTopic,
    query: String,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Vec<OpReference>, String> {
    let node = app_node_manager.get().await?;
    let chat = read(&node, chat_id).await?;
    Ok(chat.timeline.search(&chat.conversation, &query))
}

/// The message of the chat sent nearest in time to `at`, in milliseconds
/// since the UNIX epoch. None for a chat without messages.
#[tauri::command]
pub async fn get_message_nearest_to(
    chat_id: FrontendTopic,
    at: u64,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Option<OpReference>, String> {
    let node = app_node_manager.get().await?;
    let chat = read(&node, chat_id).await?;
    Ok(chat.conversation.message_nearest_to(at * 1_000).cloned())
}

/// How far the messages of each of `authors` in the chat have got.
#[tauri::command]
pub async fn get_delivery_markers(
    chat_id: FrontendTopic,
    authors: Vec<DeviceId>,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Vec<DeliveryMarkers>, String> {
    let node = app_node_manager.get().await?;
    let chat = read(&node, chat_id).await?;
    let mut deliveries = Vec::new();
    for author in authors {
        let delivery = delivery_markers::of(&node, chat.id, &chat.conversation, author)
            .await
            .map_err(|err| format!("Failed to read the delivery of messages: {err:?}"))?;
        deliveries.push(delivery);
    }
    Ok(deliveries)
}

/// How far we have read into each author's messages in the chat.
#[tauri::command]
pub async fn get_read_markers(
    chat_id: FrontendTopic,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Vec<ReadMarker>, String> {
    let node = app_node_manager.get().await?;
    let chat = read(&node, chat_id).await?;
    Ok(read_markers::of(
        &chat.timeline,
        &chat.conversation,
        &chat.read,
        node.device_id(),
    ))
}

/// Marks `messages` as read, and with them every message before the newest of
/// them in the timeline. Resolves to the markers that advanced.
#[tauri::command]
pub async fn mark_messages_as_read(
    chat_id: FrontendTopic,
    messages: Vec<OpReference>,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Vec<ReadMarker>, String> {
    let node = app_node_manager.get().await?;
    let chat = read(&node, chat_id).await?;
    let me = node.device_id();
    let newly_read = read_markers::read_along_with(
        &chat.timeline,
        &chat.conversation,
        &chat.read,
        me,
        &messages,
    );
    if newly_read.is_empty() {
        return Ok(vec![]);
    }
    let hashes = newly_read.iter().map(|placed| placed.hash).collect();
    node.mark_messages_read(chat.id, hashes)
        .await
        .map_err(|err| format!("Failed to mark the messages as read: {err:?}"))?;

    let authors: HashSet<DeviceId> = newly_read
        .iter()
        .map(|placed| placed.message.author)
        .collect();
    let mut read = chat.read.clone();
    read.extend(newly_read.iter().map(|placed| placed.message.id.clone()));
    Ok(
        read_markers::of(&chat.timeline, &chat.conversation, &read, me)
            .into_iter()
            .filter(|marker| authors.contains(&marker.author))
            .collect(),
    )
}

/// The operation `reference` names in the chat.
async fn named(node: &Node, chat: &Chat, reference: &OpReference) -> Result<Hash, String> {
    node.projection
        .resolve_op_reference(chat.id.into(), reference)
        .await
        .map_err(|err| format!("Failed to resolve the operation: {err:?}"))?
        .into_iter()
        .next()
        .ok_or_else(|| "The chat has no such operation".to_string())
}

/// The operation that carries the current version of the message, which is
/// what an edit, a delete for everyone or a reply names.
async fn current_version(node: &Node, chat: &Chat, message: &OpReference) -> Result<Hash, String> {
    let version = chat
        .conversation
        .message(message)
        .and_then(|placed| placed.message.state.content())
        .map(|content| &content.version)
        .ok_or_else(|| "The chat has no such message to act on".to_string())?;
    named(node, chat, version).await
}

/// Resolves to the timeline entry of the message.
#[tauri::command]
pub async fn send_message_in_reply(
    chat_id: FrontendTopic,
    message: String,
    media: Option<OutgoingMedia>,
    reply_to: Option<OpReference>,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<TimelineEntry, String> {
    let node = app_node_manager.get().await?;
    let reply = match &reply_to {
        Some(replied) => {
            let chat = read(&node, chat_id).await?;
            Some(current_version(&node, &chat, replied).await?)
        }
        None => None,
    };
    let chat = node
        .chat_id_of(chat_id.0)
        .await
        .map_err(|err| format!("Failed to resolve the chat: {err:?}"))?;
    let header = node
        .send_message(chat, message, media, reply)
        .await
        .map_err(|err| format!("{err:?}"))?;
    let sent = read(&node, chat_id).await?;
    let entry = sent
        .conversation
        .messages()
        .find(|placed| placed.hash == header.hash())
        .and_then(|placed| {
            sent.timeline
                .entry_of(&EntryId::Message(placed.message.id.clone()))
        })
        .cloned();
    entry.ok_or_else(|| "The chat does not show the message that was sent".to_string())
}

#[tauri::command]
pub async fn edit_message_text(
    chat_id: FrontendTopic,
    message_id: OpReference,
    text: String,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<(), String> {
    let node = app_node_manager.get().await?;
    let chat = read(&node, chat_id).await?;
    let version = current_version(&node, &chat, &message_id).await?;
    node.edit_message(chat.id, version, text)
        .await
        .map_err(|err| format!("{err:?}"))?;
    Ok(())
}

/// No `emoji` takes our reaction back.
#[tauri::command]
pub async fn react_to_message(
    chat_id: FrontendTopic,
    message_id: OpReference,
    emoji: Option<String>,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<(), String> {
    let node = app_node_manager.get().await?;
    let chat = read(&node, chat_id).await?;
    let message = named(&node, &chat, &message_id).await?;
    node.add_reaction(chat.id, message, emoji)
        .await
        .map_err(|err| format!("{err:?}"))?;
    Ok(())
}

#[tauri::command]
pub async fn delete_message_for_everyone(
    chat_id: FrontendTopic,
    message_id: OpReference,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<(), String> {
    let node = app_node_manager.get().await?;
    let chat = read(&node, chat_id).await?;
    let version = current_version(&node, &chat, &message_id).await?;
    node.delete_message_for_everyone(chat.id, version)
        .await
        .map_err(|err| format!("{err:?}"))?;
    Ok(())
}

#[tauri::command]
pub async fn delete_message_only_for_me(
    chat_id: FrontendTopic,
    message_id: OpReference,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<(), String> {
    let node = app_node_manager.get().await?;
    let chat = read(&node, chat_id).await?;
    let message = named(&node, &chat, &message_id).await?;
    node.delete_message_for_me(chat.id, message)
        .await
        .map_err(|err| format!("{err:?}"))?;
    Ok(())
}
