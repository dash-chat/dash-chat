//! Which of a chat's operations are shown.
//!
//! The node stores operations it rejects: those a blocked contact authored,
//! and those published in a group after we left it. Reading a chat leaves
//! them out here.

use std::collections::HashMap;

use dashchat_node::membership::{action_adds_member, membership_action, MembershipAction};
use dashchat_node::stores::ReadOperation;
use dashchat_node::{AgentId, AsBody, ChatPayload, DeviceGroupPayload, DeviceId, Payload};
use p2panda_auth::group::GroupMember;

use super::chat_ops::ChatOp;

/// A point at which a boolean fact flipped.
pub struct StateChange {
    /// Microseconds since the UNIX epoch.
    timestamp: u64,
    value: bool,
}

/// The value the latest of `changes`, which are oldest first, left in place
/// at `timestamp`.
fn state_at(changes: &[StateChange], timestamp: u64, initial: bool) -> bool {
    changes
        .iter()
        .take_while(|change| change.timestamp <= timestamp)
        .last()
        .map_or(initial, |change| change.value)
}

/// Whether the action leaves `device` in the group, for one that changes it.
fn membership_after(action: &MembershipAction, device: DeviceId) -> Option<bool> {
    if action_adds_member(action, device) {
        return Some(true);
    }
    match action {
        MembershipAction::Remove {
            member: GroupMember::Individual(removed),
        } if DeviceId::from(*removed) == device => Some(false),
        _ => None,
    }
}

/// When `device` joined and left a group, oldest first, from the group's
/// control operations.
pub fn membership_changes(control_ops: &[ReadOperation], device: DeviceId) -> Vec<StateChange> {
    let mut changes: Vec<StateChange> = control_ops
        .iter()
        .filter_map(|op| {
            let value = membership_after(&membership_action(&op.header)?, device)?;
            Some(StateChange {
                timestamp: op.header.extensions.timestamp().into(),
                value,
            })
        })
        .collect();
    changes.sort_by_key(|change| change.timestamp);
    changes
}

/// When we blocked and unblocked each agent, oldest first, from our device
/// group's operations.
pub fn block_changes(device_group_ops: &[ReadOperation]) -> HashMap<AgentId, Vec<StateChange>> {
    let mut changes: HashMap<AgentId, Vec<StateChange>> = HashMap::new();
    for op in device_group_ops {
        let Some(body) = op.body.as_ref().ok().and_then(Option::as_ref) else {
            continue;
        };
        let (agent, value) = match Payload::try_from_body(body) {
            Ok(Payload::DeviceGroup(DeviceGroupPayload::BlockAgent(agent))) => (agent, true),
            Ok(Payload::DeviceGroup(DeviceGroupPayload::UnblockAgent(agent))) => (agent, false),
            _ => continue,
        };
        changes.entry(agent).or_default().push(StateChange {
            timestamp: op.header.extensions.timestamp().into(),
            value,
        });
    }
    for of_agent in changes.values_mut() {
        of_agent.sort_by_key(|change| change.timestamp);
    }
    changes
}

/// Whether the chat shows `op`: it was authored while we were in the chat,
/// and while we were not blocking its author. A change of the group's info is
/// shown whoever makes it, as the node applies it.
pub fn is_shown(
    op: &ChatOp,
    my_membership: &[StateChange],
    blocks: &HashMap<AgentId, Vec<StateChange>>,
    device_agents: &HashMap<DeviceId, AgentId>,
) -> bool {
    // A late joiner is given the history from before they were added.
    if !state_at(my_membership, op.timestamp, true) {
        return false;
    }
    if matches!(op.payload, Some(ChatPayload::GroupInfo(_))) {
        return true;
    }
    let blocks_of_author = device_agents
        .get(&op.author)
        .and_then(|agent| blocks.get(agent));
    !blocks_of_author.is_some_and(|changes| state_at(changes, op.timestamp, false))
}
