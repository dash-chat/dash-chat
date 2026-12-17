//! The messages of a chat as they are now, each with the versions its text
//! went through.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use dashchat_node::stores::TombstoneReason;
use dashchat_node::{
    AgentId, ChatMessageContent, ChatPayload, DeviceId, Log, MediaBundle, OpReference, SeqNum,
};
use p2panda::Hash;
use serde::{Serialize, Serializer};

use super::chat_ops::{ChatOp, ChatOps};

fn micros_as_millis<S: Serializer>(micros: &u64, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_u64(micros / 1_000)
}

/// The text a message had from one edit to the next. The first version of a
/// message goes by the message's own id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Version {
    pub id: OpReference,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyTo {
    pub message: OpReference,
    /// The version of `message` that was replied to.
    pub version: OpReference,
    pub deleted_for_me: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageContent {
    /// The current version, whose text `text` is.
    pub version: OpReference,
    pub text: String,
    pub media: Option<MediaBundle>,
    pub reactions: BTreeMap<AgentId, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum MessageState {
    Sent(MessageContent),
    Edited(MessageContent),
    DeletedForEveryone,
}

impl MessageState {
    pub fn content(&self) -> Option<&MessageContent> {
        match self {
            Self::Sent(content) | Self::Edited(content) => Some(content),
            Self::DeletedForEveryone => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: OpReference,
    pub author: DeviceId,
    #[serde(serialize_with = "micros_as_millis")]
    pub sent_at: u64,
    pub reply_to: Option<ReplyTo>,
    #[serde(flatten)]
    pub state: MessageState,
}

/// A message with where the operation that created it sits.
pub struct PlacedMessage {
    pub message: Message,
    pub hash: Hash,
    pub lamport: u64,
    pub log: Log,
    pub seq_num: SeqNum,
    pub preaccept: bool,
}

impl PlacedMessage {
    fn of(op: &ChatOp, message: Message) -> Self {
        Self {
            message,
            hash: op.hash,
            lamport: match &op.payload {
                Some(ChatPayload::Message(content)) => content.lamport,
                _ => 0,
            },
            log: op.log,
            seq_num: op.seq_num,
            preaccept: op.preaccept,
        }
    }
}

#[derive(Default)]
pub struct Conversation {
    messages: HashMap<OpReference, PlacedMessage>,
    versions: HashMap<OpReference, Version>,
    /// The message each of its versions belongs to.
    message_of_version: HashMap<OpReference, OpReference>,
}

impl Conversation {
    pub fn messages(&self) -> impl Iterator<Item = &PlacedMessage> {
        self.messages.values()
    }

    pub fn message(&self, id: &OpReference) -> Option<&PlacedMessage> {
        self.messages.get(id)
    }

    /// The message sent nearest in time to `at`, in microseconds: of two as
    /// near, the older.
    pub fn message_nearest_to(&self, at: u64) -> Option<&OpReference> {
        self.messages
            .values()
            .min_by_key(|placed| (placed.message.sent_at.abs_diff(at), placed.message.sent_at))
            .map(|placed| &placed.message.id)
    }

    pub fn version(&self, id: &OpReference) -> Option<&Version> {
        self.versions.get(id)
    }

    pub fn message_of_version(&self, version: &OpReference) -> Option<&OpReference> {
        self.message_of_version.get(version)
    }

    fn content_mut(&mut self, version: &OpReference) -> Option<&mut MessageContent> {
        let id = self.message_of_version.get(version)?;
        match &mut self.messages.get_mut(id)?.message.state {
            MessageState::Sent(content) | MessageState::Edited(content) => Some(content),
            MessageState::DeletedForEveryone => None,
        }
    }

    fn add_version(&mut self, message: &OpReference, version: Version) {
        self.message_of_version
            .insert(version.id.clone(), message.clone());
        self.versions.insert(version.id.clone(), version);
    }

    fn send(&mut self, op: &ChatOp, id: &OpReference, sent: &ChatMessageContent) {
        let original = Version {
            id: id.clone(),
            text: sent.message.clone(),
        };
        let message = Message {
            id: id.clone(),
            author: op.author,
            sent_at: op.timestamp,
            reply_to: None,
            state: MessageState::Sent(MessageContent {
                version: id.clone(),
                text: original.text.clone(),
                media: sent.media.clone(),
                reactions: BTreeMap::new(),
            }),
        };
        self.add_version(id, original);
        self.messages
            .insert(id.clone(), PlacedMessage::of(op, message));
    }

    fn edit(&mut self, edited: &OpReference, version: Version) {
        let Some(id) = self.message_of_version.get(edited).cloned() else {
            return;
        };
        let Some(placed) = self.messages.get_mut(&id) else {
            return;
        };
        let (MessageState::Sent(content) | MessageState::Edited(content)) = &placed.message.state
        else {
            return;
        };
        placed.message.state = MessageState::Edited(MessageContent {
            version: version.id.clone(),
            text: version.text.clone(),
            ..content.clone()
        });
        self.add_version(&id, version);
    }

    fn delete_for_everyone(&mut self, op: &ChatOp, id: &OpReference) {
        let message = Message {
            id: id.clone(),
            author: op.author,
            sent_at: op.timestamp,
            reply_to: None,
            state: MessageState::DeletedForEveryone,
        };
        self.message_of_version.insert(id.clone(), id.clone());
        self.messages
            .insert(id.clone(), PlacedMessage::of(op, message));
    }

    fn reply_to(
        &self,
        replied: &OpReference,
        chat: &ChatOps,
        named: &HashMap<&OpReference, &ChatOp>,
    ) -> Option<ReplyTo> {
        if let Some(message) = self.message_of_version.get(replied) {
            return Some(ReplyTo {
                message: message.clone(),
                version: replied.clone(),
                deleted_for_me: false,
            });
        }
        // A message deleted for me is not among the messages, and neither is
        // which message a version of it was of.
        let gone = named.get(replied)?;
        (chat.tombstones.get(&gone.hash) == Some(&TombstoneReason::DeletedForMe)).then(|| ReplyTo {
            message: replied.clone(),
            version: replied.clone(),
            deleted_for_me: true,
        })
    }

    fn reply(&mut self, id: &OpReference, reply_to: ReplyTo) {
        if let Some(placed) = self.messages.get_mut(id) {
            placed.message.reply_to = Some(reply_to);
        }
    }
}

/// The operation each reference names. An operation published again keeps
/// its reference, which names the first of them, as processing resolves it.
fn named(ops: &[ChatOp]) -> HashMap<&OpReference, &ChatOp> {
    let mut named: HashMap<&OpReference, &ChatOp> = HashMap::new();
    for op in ops {
        let Some(reference) = &op.reference else {
            continue;
        };
        let first = named.entry(reference).or_insert(op);
        if (op.seq_num, op.hash) < (first.seq_num, first.hash) {
            *first = op;
        }
    }
    named
}

/// The operation that created the message a delete for everyone names: of
/// what it names, the first written, whose payload is gone with the delete.
fn deleted_for_everyone<'a>(
    targets: &BTreeSet<OpReference>,
    named: &HashMap<&OpReference, &'a ChatOp>,
    tombstones: &HashMap<Hash, TombstoneReason>,
) -> Option<&'a ChatOp> {
    targets
        .iter()
        .filter_map(|target| named.get(target).copied())
        .min_by_key(|target| (target.timestamp, target.hash))
        .filter(|target| tombstones.get(&target.hash) == Some(&TombstoneReason::DeletedForEveryone))
}

pub fn of(chat: &ChatOps) -> Conversation {
    let named = named(&chat.ops);
    let mut written: Vec<(&ChatOp, &OpReference, &ChatPayload)> = chat
        .ops
        .iter()
        .filter(|op| !chat.tombstones.contains_key(&op.hash))
        .filter_map(|op| Some((op, op.reference.as_ref()?, op.payload.as_ref()?)))
        .filter(|(op, id, _)| named[id].hash == op.hash)
        .collect();
    written.sort_by_key(|(op, _, _)| (op.timestamp, op.hash));

    let mut conversation = Conversation::default();
    for (op, id, payload) in &written {
        match payload {
            ChatPayload::Message(sent) => conversation.send(op, id, sent),
            ChatPayload::EditMessage { message, target } => {
                let version = Version {
                    id: (*id).clone(),
                    text: message.clone(),
                };
                conversation.edit(target, version);
            }
            ChatPayload::DeleteMessage { targets } => {
                let deleted = deleted_for_everyone(targets, &named, &chat.tombstones);
                if let Some((deleted, id)) =
                    deleted.and_then(|op| Some((op, op.reference.as_ref()?)))
                {
                    conversation.delete_for_everyone(deleted, id);
                }
            }
            _ => {}
        }
    }

    // What names another author's message comes after all the messages: by
    // its own author's clock it can have been written before what it names.
    for (op, id, payload) in &written {
        match payload {
            ChatPayload::Message(sent) => {
                let replied = sent.reply.as_ref();
                if let Some(reply_to) =
                    replied.and_then(|replied| conversation.reply_to(replied, chat, &named))
                {
                    conversation.reply(id, reply_to);
                }
            }
            ChatPayload::Reaction(reaction) => {
                let agent = chat.device_agents.get(&op.author);
                let reacted_to = conversation.content_mut(&reaction.target);
                if let (Some(agent), Some(content)) = (agent, reacted_to) {
                    match &reaction.emoji {
                        Some(emoji) => content.reactions.insert(*agent, emoji.clone()),
                        None => content.reactions.remove(agent),
                    };
                }
            }
            _ => {}
        }
    }
    conversation
}
