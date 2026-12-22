//! Ids of the topics we hold, typed by what each was subscribed as. Only
//! [`LocalStore::held_topic`](super::LocalStore::held_topic) builds them, so
//! holding one proves what its topic is.

use super::TopicType;
use super::local_store::InboxSide;
use crate::topic::{Topic, kind};
use crate::{ChatId, DeviceGroupId, DeviceId, TopicId};

type InboxId = Topic<kind::Inbox>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, derive_more::Deref)]
pub struct DirectChatId(ChatId);

#[derive(Clone, Copy, Debug, PartialEq, Eq, derive_more::Deref)]
pub struct GroupChatId(ChatId);

#[derive(Clone, Copy, Debug, PartialEq, Eq, derive_more::Deref)]
pub struct CodeInboxId(InboxId);

#[derive(Clone, Copy, Debug, PartialEq, Eq, derive_more::Deref)]
pub struct ReplyInboxId(InboxId);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeInboxSide {
    /// An inbox we advertise in our QR code and receive contact requests on.
    Mine,
    /// The inbox of a device whose QR we scanned, where our `ContactRequest`
    /// lives. Restored at startup until they become a contact or the code
    /// expires, so a request that didn't sync before a restart still reaches
    /// them.
    Theirs { owner: DeviceId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyInboxSide {
    /// A private inbox we minted while scanning `code_owner`'s QR, used only
    /// to receive their `ContactRequestAccept`. Never pruned: a late
    /// acceptance, possibly of an older request after a re-scan, is matched
    /// by topic whatever its expiry, so pruning one would strand that request.
    Mine { code_owner: DeviceId },
    /// A requester's private reply inbox that we publish our
    /// `ContactRequestAccept` into. Kept subscribed across restarts until the
    /// code expires, so a requester that only reaches us directly can still
    /// sync it from us.
    Theirs { requester: DeviceId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldTopic {
    DeviceGroup(DeviceGroupId),
    DirectChat(DirectChatId),
    GroupChat(GroupChatId),
    CodeInbox(CodeInboxId, CodeInboxSide),
    ReplyInbox(ReplyInboxId, ReplyInboxSide),
}

impl HeldTopic {
    pub(super) fn new(
        topic: TopicId,
        topic_type: TopicType,
        side: Option<InboxSide>,
        peer: Option<DeviceId>,
    ) -> anyhow::Result<Self> {
        let inbox = InboxId::new(*topic.as_bytes());
        Ok(match (topic_type, side, peer) {
            (TopicType::DeviceGroup, None, None) => {
                Self::DeviceGroup(DeviceGroupId::new(*topic.as_bytes()))
            }
            (TopicType::DirectChat, None, None) => {
                Self::DirectChat(DirectChatId(ChatId::from_topic_id(topic)))
            }
            (TopicType::GroupChat, None, None) => {
                Self::GroupChat(GroupChatId(ChatId::from_topic_id(topic)))
            }
            (TopicType::CodeInbox, Some(InboxSide::Mine), None) => {
                Self::CodeInbox(CodeInboxId(inbox), CodeInboxSide::Mine)
            }
            (TopicType::CodeInbox, Some(InboxSide::Theirs), Some(owner)) => {
                Self::CodeInbox(CodeInboxId(inbox), CodeInboxSide::Theirs { owner })
            }
            (TopicType::ReplyInbox, Some(InboxSide::Mine), Some(code_owner)) => {
                Self::ReplyInbox(ReplyInboxId(inbox), ReplyInboxSide::Mine { code_owner })
            }
            (TopicType::ReplyInbox, Some(InboxSide::Theirs), Some(requester)) => {
                Self::ReplyInbox(ReplyInboxId(inbox), ReplyInboxSide::Theirs { requester })
            }
            row => anyhow::bail!(
                "topic {topic:?} is stored with a side or peer its type does not have: {row:?}"
            ),
        })
    }
}
