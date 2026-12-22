//! Reading a group's info for the query cache.
//!
//! TODO: THIS WHOLE FILE IS A STOPGAP THAT BELONGS IN THE NODE.
//!
//! A device that leaves a group stays subscribed to its topic. Having authored
//! its own removal, it also generated the secret the remaining members go on
//! encrypting with, so it keeps receiving and reading what they write: a rename
//! made after we left would show here.
//!
//! The node must stop accepting the operations of a group this device is out
//! of. Once it does, delete this file and have a `get_group_info` command call
//! `Node::get_group_info`. The stores hide the same operations in
//! `packages/stores/src/chats/op-visibility.ts`, which goes with it.

use dashchat_node::membership::{action_adds_member, membership_action, MembershipAction};
use dashchat_node::{AsBody, ChatId, ChatPayload, DeviceId, GroupInfo, Node, Payload, SeqNum};
use p2panda_auth::group::GroupMember;
use tauri::State;

use crate::node::AppNodeManager;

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
                    member: GroupMember::Individual(removed),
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
