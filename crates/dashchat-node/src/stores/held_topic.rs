//! Ids of the topics we hold, typed by the role each was subscribed with.
//! Only [`LocalStore::held_topic`](super::LocalStore::held_topic) builds
//! them, so holding one proves what its topic is.

use super::{InboxRole, SpaceRole, TopicRole};
use crate::{ChatId, DeviceGroupId, InboxId, TopicId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, derive_more::Deref)]
pub struct DirectChatId(ChatId);

#[derive(Clone, Copy, Debug, PartialEq, Eq, derive_more::Deref)]
pub struct GroupChatId(ChatId);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldInbox {
    topic: InboxId,
    role: InboxRole,
}

impl HeldInbox {
    pub fn topic(&self) -> InboxId {
        self.topic
    }

    pub fn role(&self) -> InboxRole {
        self.role
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldTopic {
    DeviceGroup(DeviceGroupId),
    DirectChat(DirectChatId),
    GroupChat(GroupChatId),
    Inbox(HeldInbox),
}

impl HeldTopic {
    pub(super) fn new(topic: TopicId, role: TopicRole) -> Self {
        match role {
            TopicRole::Space(SpaceRole::DeviceGroup) => {
                Self::DeviceGroup(DeviceGroupId::from_topic_id(topic))
            }
            TopicRole::Space(SpaceRole::DirectChat) => {
                Self::DirectChat(DirectChatId(ChatId::from_topic_id(topic)))
            }
            TopicRole::Space(SpaceRole::GroupChat) => {
                Self::GroupChat(GroupChatId(ChatId::from_topic_id(topic)))
            }
            TopicRole::Inbox(role) => Self::Inbox(HeldInbox {
                topic: InboxId::from_topic_id(topic),
                role,
            }),
        }
    }
}
