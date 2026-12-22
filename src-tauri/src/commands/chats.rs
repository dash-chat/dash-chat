use std::collections::{BTreeMap, HashMap};

use dashchat_node::membership::{action_adds_member, membership_action, MembershipAction};
use dashchat_node::{
    stores::TombstoneReason, AckedOp, AgentId, AsBody, ChatId, ChatPayload, DeviceId, GroupInfo,
    Node, OutgoingMedia, Payload, RemoveGroupMemberError, SeqNum,
};
use p2panda_auth::{Access, AccessLevel};
use p2panda_core::Hash;
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::commands::logs::{simplify, SimplifiedOperation};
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

/// When this device last left the group, in microseconds since the UNIX
/// epoch, if it is out of it now.
async fn left_group_at(node: &Node, chat_id: ChatId) -> anyhow::Result<Option<u64>> {
    let me = node.device_id();
    let mut membership_changes: Vec<(u64, bool)> = node
        .get_group_control_ops(chat_id)
        .await?
        .iter()
        .filter_map(|op| {
            let action = membership_action(&op.header)?;
            let is_member = match &action {
                action if action_adds_member(action, me) => true,
                MembershipAction::Remove {
                    member: p2panda_auth::group::GroupMember::Individual(removed),
                } if DeviceId::from(*removed) == me => false,
                _ => return None,
            };
            Some((op.header.extensions.timestamp().into(), is_member))
        })
        .collect();
    membership_changes.sort_by_key(|(changed_at, _)| *changed_at);
    Ok(match membership_changes.last() {
        Some((left_at, false)) => Some(*left_at),
        _ => None,
    })
}

// TODO: THIS IS A STOPGAP THAT BELONGS IN THE NODE.
//
// A device that leaves a group stays subscribed to its topic. Having authored
// its own removal, it also generated the secret the remaining members go on
// encrypting with, so it keeps receiving and reading what they write: a rename
// made after we left would show here.
//
// The node must stop accepting the operations of a group this device is out
// of. Once it does, delete `left_group_at` and this function, and have
// `get_group_info` call `Node::get_group_info` again. The stores hide the same
// operations in `packages/stores/src/chats/op-visibility.ts`, which goes
// with it.
/// The latest info the group was given while this device was in it.
async fn group_info_while_member(
    node: &Node,
    chat_id: ChatId,
) -> anyhow::Result<Option<GroupInfo>> {
    let left_at = left_group_at(node, chat_id).await?;
    let log_id = node.app_message_log_id(chat_id.into()).await?;
    let mut latest: Option<((u64, SeqNum), GroupInfo)> = None;
    for author in node.op_store.get_authors(log_id).await? {
        for op in node.op_store.get_log(&author, &log_id, None).await? {
            let Some(body) = op.body.as_ref().ok().and_then(Option::as_ref) else {
                continue;
            };
            let Ok(Payload::Chat(ChatPayload::GroupInfo(info))) = Payload::try_from_body(body)
            else {
                continue;
            };
            let written_at: u64 = op.header.extensions.timestamp().into();
            if left_at.is_some_and(|left_at| written_at >= left_at) {
                continue;
            }
            let place = (written_at, op.header.seq_num);
            if latest
                .as_ref()
                .is_none_or(|(latest_place, _)| place > *latest_place)
            {
                latest = Some((place, info));
            }
        }
    }
    Ok(latest.map(|(_, info)| info))
}

/// The group's name, description and image. None for a group nobody has
/// named yet.
#[tauri::command]
pub async fn get_group_info(
    chat_id: ChatId,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Option<GroupInfo>, String> {
    let node = app_node_manager.get().await?;
    group_info_while_member(&node, chat_id)
        .await
        .map_err(|e| format!("Failed to get group info: {e:?}"))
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
    ops.into_iter()
        .map(|op| {
            simplify(
                Some(&node),
                chat_id.into(),
                op.hash,
                op.header,
                op.body,
                None,
            )
        })
        .collect::<anyhow::Result<Vec<SimplifiedOperation>>>()
        .map_err(|e| format!("{e:?}"))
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
