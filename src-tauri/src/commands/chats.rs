use std::collections::{BTreeMap, HashMap};

use dashchat_node::{
    stores::TombstoneReason, AckedOp, AgentId, ChatId, DeviceId, GroupInfo, MessageCursor,
    MessagesPage, Node, OutgoingMedia, RemoveGroupMemberError,
};
use futures::Stream;
use p2panda_auth::{Access, AccessLevel};
use p2panda_core::Hash;
use serde::{Deserialize, Serialize};
use tauri::State;
use tauri_plugin_subscriptions::subscription;
use tokio_stream::wrappers::WatchStream;

use crate::commands::logs::{read_body, simplify, SimplifiedOperation};
use crate::node::node_slot::node_stream_values;
use crate::node::{AppNodeManager, FrontendTopic};

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GroupMember {
    pub agent_id: AgentId,
    pub device_ids: Vec<DeviceId>,
    pub is_admin: bool,
}

/// The id the operations of the chat the frontend named live under now.
async fn chat_id_of(node: &Node, chat_id: FrontendTopic) -> Result<ChatId, String> {
    node.chat_id_of(chat_id.0)
        .await
        .map_err(|err| format!("Failed to resolve the chat: {err:?}"))
}

#[tauri::command]
pub async fn create_group(
    initial_members: Vec<AgentId>,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<ChatId, String> {
    let node = app_node_manager.get().await?;
    let mut members = std::collections::BTreeMap::new();
    for agent_id in initial_members {
        let device_id = node
            .projection
            .lookup_contact_by_agent_id(agent_id)
            .await
            .map_err(|e| format!("Failed to look up contact: {e:?}"))?
            .ok_or_else(|| format!("No device found for agent {:?}", agent_id))?;
        members.insert(*device_id, Access::write());
    }
    node.create_chat_group(members)
        .await
        .map_err(|e| format!("Failed to create group: {e:?}"))
}

#[tauri::command]
pub async fn set_group_info(
    chat_id: ChatId,
    info: GroupInfo,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<(), String> {
    let node = app_node_manager.get().await?;
    node.set_group_info(chat_id, info)
        .await
        .map_err(|e| format!("Failed to set group info: {e:?}"))?;
    Ok(())
}

#[tauri::command]
pub async fn add_group_member(
    chat_id: ChatId,
    agent_id: AgentId,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<(), String> {
    let node = app_node_manager.get().await?;
    let device_id = node
        .projection
        .lookup_contact_by_agent_id(agent_id)
        .await
        .map_err(|e| format!("Failed to look up contact: {e:?}"))?
        .ok_or_else(|| format!("No device found for agent {:?}", agent_id))?;
    node.add_group_member(chat_id, *device_id, Access::write())
        .await
        .map_err(|e| format!("Failed to add group member: {e:?}"))
}

#[tauri::command]
pub async fn send_message(
    chat_id: FrontendTopic,
    message: String,
    media: Option<OutgoingMedia>,
    reply: Option<Hash>,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Hash, String> {
    let node = app_node_manager.get().await?;
    let chat_id = chat_id_of(&node, chat_id).await?;
    let header = node
        .send_message(chat_id, message, media, reply)
        .await
        .map_err(|err| format!("{err:?}"))?;
    Ok(header.hash())
}

#[tauri::command]
pub async fn edit_message(
    chat_id: FrontendTopic,
    edit_hash: Hash,
    message: String,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Hash, String> {
    let node = app_node_manager.get().await?;
    let chat_id = chat_id_of(&node, chat_id).await?;
    let header = node
        .edit_message(chat_id, edit_hash, message)
        .await
        .map_err(|err| format!("{err:?}"))?;
    Ok(header.hash())
}

#[tauri::command]
pub async fn delete_message(
    chat_id: FrontendTopic,
    target_hash: Hash,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Hash, String> {
    let node = app_node_manager.get().await?;
    let chat_id = chat_id_of(&node, chat_id).await?;
    let header = node
        .delete_message_for_everyone(chat_id, target_hash)
        .await
        .map_err(|err| format!("{err:?}"))?;
    Ok(header.hash())
}

#[tauri::command]
pub async fn delete_message_for_me(
    chat_id: FrontendTopic,
    target_hash: Hash,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Hash, String> {
    let node = app_node_manager.get().await?;
    let chat_id = chat_id_of(&node, chat_id).await?;
    let header = node
        .delete_message_for_me(chat_id, target_hash)
        .await
        .map_err(|err| format!("{err:?}"))?;
    Ok(header.hash())
}

#[tauri::command]
pub async fn get_tombstones(
    chat_id: FrontendTopic,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<HashMap<Hash, TombstoneReason>, String> {
    let node = app_node_manager.get().await?;
    let chat_id = chat_id_of(&node, chat_id).await?;
    node.chat_tombstones(chat_id)
        .await
        .map_err(|err| format!("{err:?}"))
}

#[tauri::command]
pub async fn get_message_acks(
    chat_id: FrontendTopic,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<BTreeMap<DeviceId, AckedOp>, String> {
    let node = app_node_manager.get().await?;
    let chat_id = chat_id_of(&node, chat_id).await?;
    node.projection
        .delivered_acks(chat_id.into())
        .await
        .map_err(|err| format!("{err:?}"))
}

/// One page of the messages of a chat, as the node holds them: the `limit`
/// latest ones before `before`, or the latest of all.
#[tauri::command]
pub async fn get_messages(
    chat_id: FrontendTopic,
    before: Option<MessageCursor>,
    limit: u32,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<MessagesPage, String> {
    let node = app_node_manager.get().await?;
    node.messages_page(chat_id.0, before, limit)
        .await
        .map_err(|err| format!("Failed to get the messages: {err:?}"))
}

#[tauri::command]
pub async fn get_unread_count(
    chat_id: FrontendTopic,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<usize, String> {
    let node = app_node_manager.get().await?;
    node.unread_count(chat_id.0)
        .await
        .map_err(|err| format!("Failed to count the unread messages: {err:?}"))
}

/// A number that goes up each time `get_messages` may answer differently
/// for the chat.
#[subscription]
pub fn subscribe_messages(chat_id: FrontendTopic) -> impl Stream<Item = u64> {
    node_stream_values(move |node| WatchStream::new(node.subscribe_messages(chat_id.0)))
}

#[tauri::command]
pub async fn send_reaction(
    chat_id: FrontendTopic,
    target: Hash,
    emoji: Option<String>,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<(), String> {
    let node = app_node_manager.get().await?;
    let chat_id = chat_id_of(&node, chat_id).await?;
    node.add_reaction(chat_id, target, emoji)
        .await
        .map_err(|err| format!("{err:?}"))?;
    Ok(())
}

#[tauri::command]
pub async fn mark_messages_read(
    chat_id: FrontendTopic,
    message_hashes: Vec<Hash>,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<(), String> {
    let node = app_node_manager.get().await?;
    let chat_id = chat_id_of(&node, chat_id).await?;
    node.mark_messages_read(chat_id, message_hashes)
        .await
        .map_err(|e| format!("Failed to mark messages as read: {e:?}"))
}

#[tauri::command]
pub async fn get_group_chats(
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Vec<ChatId>, String> {
    let node = app_node_manager.get().await?;
    node.get_groups()
        .await
        .map_err(|e| format!("Failed to get groups: {e:?}"))
}

/// The group's Create / Add / Remove / Promote / Demote operations, which live in p2panda's
/// per-author group-control logs rather than the chat topic's log `get_log` serves.
#[tauri::command]
pub async fn get_group_control_log(
    chat_id: ChatId,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Vec<SimplifiedOperation>, String> {
    let node = app_node_manager.get().await?;
    let ops = node
        .get_group_control_ops(chat_id)
        .await
        .map_err(|e| format!("Failed to get group control log: {e:?}"))?;
    let mut log = Vec::with_capacity(ops.len());
    for op in ops {
        let body = read_body(&node, chat_id.into(), op.body)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let simplified = simplify(Some(&node), chat_id.into(), op.hash, op.header, body, None)
            .map_err(|e| format!("{e:?}"))?;
        log.push(simplified);
    }
    Ok(log)
}

#[tauri::command]
pub async fn get_group_members(
    chat_id: ChatId,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Vec<GroupMember>, String> {
    let node = app_node_manager.get().await?;
    let members = node
        .get_group_members(chat_id)
        .await
        .map_err(|e| format!("Failed to get group members: {e:?}"))?;
    let my_device_id = node.device_id();
    let my_agent_id = node.agent_id();
    let mut grouped: std::collections::BTreeMap<AgentId, GroupMember> =
        std::collections::BTreeMap::new();
    for (device_id, access) in members {
        let agent_id = if device_id == my_device_id {
            my_agent_id
        } else {
            node.projection
                .lookup_contact_by_device_id(device_id)
                .await
                .map_err(|e| format!("Failed to lookup contact: {e:?}"))?
                .unwrap_or_else(|| {
                    AgentId::from_bytes(device_id.as_bytes())
                        .expect("DeviceId is a valid 32-byte key")
                })
        };
        let is_admin = access.level >= AccessLevel::Manage;
        let entry = grouped.entry(agent_id).or_insert_with(|| GroupMember {
            agent_id,
            device_ids: Vec::new(),
            is_admin: false,
        });
        entry.device_ids.push(device_id);
        entry.is_admin |= is_admin;
    }
    Ok(grouped.into_values().collect())
}

#[tauri::command]
pub async fn remove_group_member(
    chat_id: ChatId,
    agent_id: AgentId,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<(), String> {
    let node = app_node_manager.get().await?;
    let device_id = node
        .projection
        .lookup_contact_by_agent_id(agent_id)
        .await
        .map_err(|e| format!("{e:?}"))?
        .ok_or_else(|| format!("No device found for agent {:?}", agent_id))?;
    node.remove_group_member(chat_id, *device_id)
        .await
        .map_err(|e| format!("{e:?}"))
}

#[tauri::command]
pub async fn promote_group_member_to_admin(
    chat_id: ChatId,
    agent_id: AgentId,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<(), String> {
    let node = app_node_manager.get().await?;
    let device_id = node
        .projection
        .lookup_contact_by_agent_id(agent_id)
        .await
        .map_err(|e| format!("{e:?}"))?
        .ok_or_else(|| format!("No device found for agent {:?}", agent_id))?;
    node.promote_group_member_to_admin(chat_id, *device_id)
        .await
        .map_err(|e| format!("Failed to promote group member to admin: {e:?}"))
}

#[tauri::command]
pub async fn leave_group(
    chat_id: ChatId,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<(), RemoveGroupMemberError> {
    let node = app_node_manager
        .get()
        .await
        .map_err(|e| RemoveGroupMemberError::from(anyhow::anyhow!(e)))?;
    let my_device_id = node.device_id();
    node.remove_group_member(chat_id, *my_device_id)
        .await
        .map_err(RemoveGroupMemberError::from)
}
