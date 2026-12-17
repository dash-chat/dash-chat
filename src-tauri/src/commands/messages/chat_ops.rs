//! What a chat's messages are read from: its chat operations, in whichever
//! log they sit, and what else its timeline shows.

use std::collections::{BTreeSet, HashMap, HashSet};

use dashchat_node::stores::{ReadOperation, TombstoneReason};
use dashchat_node::{
    AgentId, AsBody, ChatId, ChatPayload, ChatRef, DeviceGroupPayload, DeviceId, Log, Node,
    OpReference, Payload, PreacceptOp, SeqNum,
};
use p2panda::operation::Header;
use p2panda::Hash;

use super::visibility;

pub struct ChatOp {
    pub hash: Hash,
    /// `None` for an operation whose payload never reached us readable.
    pub reference: Option<OpReference>,
    pub author: DeviceId,
    pub log: Log,
    pub seq_num: SeqNum,
    /// Microseconds since the UNIX epoch.
    pub timestamp: u64,
    /// Whether the operation sits in a log from before the chat's contact
    /// request was accepted.
    pub preaccept: bool,
    /// `None` when the payload was deleted, does not decrypt or is not a
    /// chat's.
    pub payload: Option<ChatPayload>,
}

impl ChatOp {
    fn of_header(header: &Header, preaccept: bool) -> Self {
        let author = DeviceId::from(header.verifying_key);
        Self {
            hash: header.hash(),
            reference: None,
            author,
            log: Log::new(author, header.extensions.log_id()),
            seq_num: header.seq_num,
            timestamp: header.extensions.timestamp().into(),
            preaccept,
            payload: None,
        }
    }

    fn in_chat_log(op: &ReadOperation, references: &HashMap<Hash, OpReference>) -> Self {
        let body = op.body.as_ref().ok().and_then(Option::as_ref);
        let payload = match body.map(Payload::try_from_body) {
            Some(Ok(Payload::Chat(payload))) => Some(payload),
            _ => None,
        };
        // Only processing records a reference, and an operation can be read
        // before then.
        let reference = references
            .get(&op.hash)
            .cloned()
            .or_else(|| body.map(|body| OpReference::of_op(&op.header, &body.to_bytes())));
        Self {
            reference,
            payload,
            ..Self::of_header(&op.header, false)
        }
    }

    fn in_preaccept_log(
        header: &Header,
        op: &Option<PreacceptOp>,
        references: &HashMap<Hash, OpReference>,
    ) -> Self {
        let reference = references.get(&header.hash()).cloned().or_else(|| {
            op.as_ref()
                .map(|op| OpReference::of_op(header, &op.plaintext))
        });
        Self {
            reference,
            payload: op.as_ref().map(|op| op.payload.clone()),
            ..Self::of_header(header, true)
        }
    }
}

/// What a timeline shows that is not a message: a group-control operation, or
/// in a direct chat our reporting, blocking or unblocking of the peer.
pub struct OtherEntry {
    pub hash: Hash,
    pub timestamp: u64,
    pub author: DeviceId,
}

impl OtherEntry {
    fn of(op: &ReadOperation) -> Self {
        Self {
            hash: op.hash,
            timestamp: op.header.extensions.timestamp().into(),
            author: DeviceId::from(op.header.verifying_key),
        }
    }
}

pub struct ChatOps {
    pub ops: Vec<ChatOp>,
    /// The messages we marked as read.
    pub read: HashSet<OpReference>,
    pub tombstones: HashMap<Hash, TombstoneReason>,
    pub device_agents: HashMap<DeviceId, AgentId>,
    pub others: Vec<OtherEntry>,
}

async fn logs_of_all_authors(
    node: &Node,
    topic: dashchat_node::TopicId,
) -> anyhow::Result<Vec<ReadOperation>> {
    let log_id = node.app_message_log_id(topic).await?;
    let mut ops = Vec::new();
    for author in node.op_store.get_authors(log_id).await? {
        ops.extend(node.op_store.get_log(&author, &log_id, None).await?);
    }
    Ok(ops)
}

async fn agents_of(
    node: &Node,
    devices: BTreeSet<DeviceId>,
) -> anyhow::Result<HashMap<DeviceId, AgentId>> {
    let mut agents = HashMap::new();
    for device in devices {
        let agent = if device == node.device_id() {
            Some(node.agent_id())
        } else {
            node.lookup_contact(device).await?
        };
        if let Some(agent) = agent {
            agents.insert(device, agent);
        }
    }
    Ok(agents)
}

/// The messages of `chat` our device group's operations mark as read.
fn read_messages(device_group_ops: &[ReadOperation], chat: ChatRef) -> HashSet<OpReference> {
    device_group_ops
        .iter()
        .filter_map(|op| op.body.as_ref().ok()?.as_ref())
        .filter_map(|body| match Payload::try_from_body(body) {
            Ok(Payload::DeviceGroup(DeviceGroupPayload::ReadMessages(read)))
                if read.chat == chat =>
            {
                Some(read.messages)
            }
            _ => None,
        })
        .flatten()
        .collect()
}

/// The agent a device group operation reports, blocks or unblocks.
fn agent_acted_on(op: &ReadOperation) -> Option<AgentId> {
    let body = op.body.as_ref().ok()?.as_ref()?;
    match Payload::try_from_body(body).ok()? {
        Payload::DeviceGroup(
            DeviceGroupPayload::BlockAgent(agent) | DeviceGroupPayload::UnblockAgent(agent),
        ) => Some(agent),
        Payload::DeviceGroup(DeviceGroupPayload::ReportContact(report)) => Some(report.agent_id),
        _ => None,
    }
}

async fn other_entries(
    node: &Node,
    chat_id: ChatId,
    group_control_ops: Option<&[ReadOperation]>,
    device_group_ops: &[ReadOperation],
) -> anyhow::Result<Vec<OtherEntry>> {
    if let Some(control_ops) = group_control_ops {
        return Ok(control_ops.iter().map(OtherEntry::of).collect());
    }
    let Some(peer) = node.projection.direct_chat_peer(chat_id).await? else {
        return Ok(vec![]);
    };
    let Some(peer_agent) = node.lookup_contact(peer).await? else {
        return Ok(vec![]);
    };
    Ok(device_group_ops
        .iter()
        .filter(|op| agent_acted_on(op) == Some(peer_agent))
        .map(OtherEntry::of)
        .collect())
}

pub async fn load(node: &Node, chat_id: ChatId) -> anyhow::Result<ChatOps> {
    let chat_id = node.current_chat_id(chat_id).await?;
    let references = node.recorded_op_references(chat_id.into()).await?;
    let chat_log = logs_of_all_authors(node, chat_id.into()).await?;
    let preaccept_logs = node.preaccept_chat_ops(chat_id).await?;
    let device_group_ops = logs_of_all_authors(node, node.device_group_topic().into()).await?;
    let group_control_ops = if node.projection.is_group_chat(chat_id).await? {
        Some(node.get_group_control_ops(chat_id).await?)
    } else {
        None
    };
    let stored: Vec<ChatOp> = chat_log
        .iter()
        .map(|op| ChatOp::in_chat_log(op, &references))
        .chain(
            preaccept_logs
                .iter()
                .map(|(header, op)| ChatOp::in_preaccept_log(header, op, &references)),
        )
        .collect();
    let device_agents = agents_of(node, stored.iter().map(|op| op.author).collect()).await?;
    let my_membership = visibility::membership_changes(
        group_control_ops.as_deref().unwrap_or_default(),
        node.device_id(),
    );
    let blocks = visibility::block_changes(&device_group_ops);
    let ops = stored
        .into_iter()
        .filter(|op| visibility::is_shown(op, &my_membership, &blocks, &device_agents))
        .collect();
    Ok(ChatOps {
        tombstones: node.chat_tombstones(chat_id).await?,
        read: read_messages(&device_group_ops, node.chat_ref(chat_id.into()).await?),
        others: other_entries(
            node,
            chat_id,
            group_control_ops.as_deref(),
            &device_group_ops,
        )
        .await?,
        device_agents,
        ops,
    })
}
