//! Topics for pub/sub.
//!
//! # List of topics
//!
//! ## `Auth` (ActorId)
//!
//! KeyBundle and Auth control messages are published to this topic.
//!
//! ## `Space` (SpaceId)
//!
//! All other control messages specific to a space are published to this topic:
//!
//! - SpaceMembership
//! - SpaceUpdate
//! - Application
//!
//!
//!
//! - Published by
//! - `Inbox`: topic for inbox messages (e.g. contact requests)
//! - `DeviceGroup`: topic for device group messages (e.g. device group invitations)
//! - `Chat`: topic for chat messages (e.g. direct chat messages)
//! - `GroupChat`: topic for group chat messages (e.g. group chat messages)
//! - `Untyped`: topic for untyped messages (e.g. messages with no specific topic)

use aliased::Aliasing;
use p2panda::operation::LogId;
use p2panda::{SigningKey, VerifyingKey};
use p2panda_store::{SqliteStore, topics::TopicStore};
use serde::{Deserialize, Serialize};
use sqlx::{Sqlite, encode::IsNull, error::BoxDynError};

pub type TopicId = p2panda::Topic;

/// The single topic an application log belongs to, or `None` if the log has no association yet.
///
/// "Application log" here refers to p2panda's split of spaces into application and control logs.
/// The application log is specified as `log_id = digest(space_id ++ "space_application/v1")`.
/// Under proper use, there will only ever be one topic per application log.
///
/// This function must NOT be used for other types of logs, where the 1:1 mapping is not guaranteed.
pub async fn resolve_application_topic(
    store: &SqliteStore,
    author: &VerifyingKey,
    log_id: &LogId,
) -> anyhow::Result<Option<TopicId>> {
    let mut topics: Vec<TopicId> = store.resolve_topics(author, log_id).await?;
    anyhow::ensure!(
        topics.len() <= 1,
        "application log resolved to {} topics, expected at most one. author: {:?}, log: {:?}",
        topics.len(),
        author.aliased(),
        log_id.aliased(),
    );
    Ok(topics.pop())
}

// conversion traits for p2panda core types.

/// The log an author's application operations on a space-backed topic live
/// in. Chats and the device group are spaces; p2panda keeps what is published
/// into a space apart from the space's control logs.
pub fn application_log_id(topic: TopicId) -> LogId {
    p2panda::spaces::application_log_id(topic.into())
}

/// The path, within an inbox topic, of the sub-log each device writes its
/// contact requests to.
pub const CONTACT_REQUESTS_LOG_PATH: &str = "/contact_requests/v1";

/// The log [`CONTACT_REQUESTS_LOG_PATH`] names in the inbox `topic`.
pub fn contact_requests_log_id(topic: TopicId) -> LogId {
    LogId::from_topic_and_path(topic, CONTACT_REQUESTS_LOG_PATH)
}

/// The path, within an inbox topic, of the sub-log each device writes its
/// acceptances of contact requests to.
pub const CONTACT_ACCEPTS_LOG_PATH: &str = "/contact_accepts/v1";

/// The log [`CONTACT_ACCEPTS_LOG_PATH`] names in the inbox `topic`.
pub fn contact_accepts_log_id(topic: TopicId) -> LogId {
    LogId::from_topic_and_path(topic, CONTACT_ACCEPTS_LOG_PATH)
}

/// The path, within an inbox topic, of the sub-log that holds what `sender`
/// writes to the inbox's owner before the two are contacts.
pub fn preaccept_log_path(sender: crate::DeviceId) -> String {
    format!("/preaccept/v1/{}", sender.to_hex())
}

/// The log [`preaccept_log_path`] names in `inbox`.
pub fn preaccept_log_id(inbox: InboxId, sender: crate::DeviceId) -> LogId {
    LogId::from_topic_and_path(inbox.into(), &preaccept_log_path(sender))
}

impl From<ChatId> for LogId {
    fn from(value: ChatId) -> Self {
        application_log_id(value.into())
    }
}

impl From<DeviceGroupId> for LogId {
    fn from(value: DeviceGroupId) -> Self {
        application_log_id(value.into())
    }
}

impl From<InboxId> for LogId {
    fn from(value: InboxId) -> Self {
        contact_requests_log_id(value.into())
    }
}

/// Defines the id of one kind of topic. The type says what the id is meant
/// to name and proves nothing: ids come in from the frontend, from peers and
/// from the database. What a topic we hold really is comes from the role it
/// was subscribed with, see [`HeldTopic`](crate::stores::HeldTopic).
macro_rules! topic_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(
            Copy,
            Clone,
            Hash,
            Eq,
            PartialEq,
            PartialOrd,
            Ord,
            derive_more::Deref,
            derive_more::Display,
            derive_more::Debug,
        )]
        #[display("{}", self.0.to_hex())]
        #[debug("{}", self)]
        pub struct $name(TopicId);

        impl $name {
            pub(crate) fn new(id: [u8; 32]) -> Self {
                Self(TopicId::from(id))
            }

            pub fn from_topic_id(topic_id: TopicId) -> Self {
                Self(topic_id)
            }

            pub fn as_bytes(&self) -> &[u8; 32] {
                self.0.as_bytes()
            }

            pub fn to_vec(&self) -> Vec<u8> {
                self.0.as_bytes().to_vec()
            }

            pub fn alias_named(self, name: &str) -> Self {
                self.0.alias_named(name);
                contact_requests_log_id(self.0).alias_named(name);
                application_log_id(self.0).alias_named(name);
                self
            }
        }

        impl From<$name> for TopicId {
            fn from(topic: $name) -> Self {
                topic.0
            }
        }

        impl From<$name> for String {
            fn from(topic: $name) -> Self {
                topic.to_string()
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(&hex::encode(self.0.as_bytes()))
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let hex = String::deserialize(deserializer)?;
                let bytes = hex::decode(hex).map_err(serde::de::Error::custom)?;
                let bytes: [u8; 32] = bytes
                    .try_into()
                    .map_err(|_| serde::de::Error::custom("a topic id is 32 bytes"))?;
                Ok(Self::new(bytes))
            }
        }

        impl sqlx::Type<Sqlite> for $name {
            fn type_info() -> <Sqlite as sqlx::Database>::TypeInfo {
                <Vec<u8> as sqlx::Type<Sqlite>>::type_info()
            }
        }

        impl sqlx::Encode<'_, Sqlite> for $name {
            fn encode_by_ref(
                &self,
                buf: &mut <Sqlite as sqlx::Database>::ArgumentBuffer,
            ) -> Result<IsNull, BoxDynError> {
                <Vec<u8> as sqlx::Encode<Sqlite>>::encode(self.to_vec(), buf)
            }
        }

        impl sqlx::Decode<'_, Sqlite> for $name {
            fn decode(
                value: <Sqlite as sqlx::Database>::ValueRef<'_>,
            ) -> Result<Self, BoxDynError> {
                let bytes = <Vec<u8> as sqlx::Decode<Sqlite>>::decode(value)?;
                let bytes: [u8; 32] = bytes.try_into().map_err(|_| "Topic is not 32 bytes")?;
                Ok(Self::new(bytes))
            }
        }
    };
}

topic_id!(
    /// The id of a chat, direct or group.
    ChatId
);
topic_id!(DeviceGroupId);
topic_id!(InboxId);
topic_id!(
    /// A topic id read from a database column that holds topics of any kind.
    StoredTopic
);

/// The id of a topic that is a p2panda space.
pub trait SpaceTopicId: Copy + Into<TopicId> {}
impl SpaceTopicId for ChatId {}
impl SpaceTopicId for DeviceGroupId {}

impl ChatId {
    pub fn random() -> Self {
        let pk = SigningKey::generate().verifying_key();
        Self::new(*pk.as_bytes())
    }
}

impl InboxId {
    pub fn random() -> Self {
        Self::new(rand::random())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOPIC_BYTES: [u8; 32] = [0xab; 32];
    const TOPIC_HEX: &str = "abababababababababababababababababababababababababababababababab";

    #[test]
    fn preaccept_log_id_is_one_per_sender_and_inbox() {
        let device =
            |n: u8| crate::DeviceId::from(SigningKey::from_bytes(&[n; 32]).verifying_key());
        let (alice, bobbi) = (device(1), device(2));
        let inbox = InboxId::random();

        assert_eq!(
            preaccept_log_id(inbox, alice),
            preaccept_log_id(inbox, alice)
        );
        assert_ne!(
            preaccept_log_id(inbox, alice),
            preaccept_log_id(inbox, bobbi)
        );
        assert_ne!(
            preaccept_log_id(inbox, alice),
            preaccept_log_id(InboxId::random(), alice)
        );
        assert_ne!(preaccept_log_id(inbox, alice), LogId::from(inbox));
    }

    #[test]
    fn serializes_to_quoted_hex_string() {
        let topic = ChatId::new(TOPIC_BYTES);
        assert_eq!(
            serde_json::to_string(&topic).unwrap(),
            format!("\"{}\"", TOPIC_HEX)
        );
    }
}
