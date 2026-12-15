//! Ids of the topics we hold, typed by the role each was subscribed with.
//! Only [`LocalStore::held_topic`](super::LocalStore::held_topic) builds
//! them, so holding one proves what its topic is.

use super::{InboxRole, SpaceRole, TopicRole};
use crate::topic::kind;
use crate::{ChatId, DeviceGroupId, Topic, TopicId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, derive_more::Deref)]
pub struct DirectChatId(ChatId);

#[derive(Clone, Copy, Debug, PartialEq, Eq, derive_more::Deref)]
pub struct GroupChatId(ChatId);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldInbox {
    topic: Topic<kind::Inbox>,
    role: InboxRole,
}

impl HeldInbox {
    pub fn topic(&self) -> Topic<kind::Inbox> {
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
        let bytes = *topic.as_bytes();
        match role {
            TopicRole::Space(SpaceRole::DeviceGroup) => Self::DeviceGroup(Topic::new(bytes)),
            TopicRole::Space(SpaceRole::DirectChat) => {
                Self::DirectChat(DirectChatId(Topic::new(bytes)))
            }
            TopicRole::Space(SpaceRole::GroupChat) => {
                Self::GroupChat(GroupChatId(Topic::new(bytes)))
            }
            TopicRole::Inbox(role) => Self::Inbox(HeldInbox {
                topic: Topic::new(bytes),
                role,
            }),
        }
    }
}
