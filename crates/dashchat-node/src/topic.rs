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

use std::marker::PhantomData;

use aliased::Aliasing;
use p2panda::operation::LogId;
use p2panda::{SigningKey, VerifyingKey};
use p2panda_spaces::ActorId;
use p2panda_store::{SqliteStore, topics::TopicStore};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sqlx::{Sqlite, encode::IsNull, error::BoxDynError};

pub trait TopicKind:
    Default
    + Clone
    + Copy
    + Send
    + Sync
    + Serialize
    + DeserializeOwned
    + std::hash::Hash
    + Eq
    + PartialEq
    + PartialOrd
    + Ord
    + std::fmt::Display
    + std::fmt::Debug
    + 'static
{
}

/// A topic kind which can be registered in the database to be automatically initialized at node startup
pub trait AutoRegisteredTopic: TopicKind {}

pub type DeviceGroupTopic = ActorId;

pub type UntypedTopic = Topic<kind::Untyped>;

pub mod kind {
    use super::*;

    macro_rules! topic_kind {
        ($name:ident) => {
            topic_kind_no_auto_register!($name);
            impl AutoRegisteredTopic for $name {}
        };
    }

    macro_rules! topic_kind_no_auto_register {
        ($name:ident) => {
            #[derive(
                Clone,
                Copy,
                PartialEq,
                Eq,
                PartialOrd,
                Ord,
                Hash,
                Serialize,
                Deserialize,
                derive_more::Display,
                derive_more::Debug,
            )]
            #[display("{}", stringify!($name))]
            #[debug("{}", stringify!($name))]
            pub struct $name;
            impl TopicKind for $name {}
            impl Default for $name {
                fn default() -> Self {
                    Self
                }
            }
        };
    }

    topic_kind!(DeviceGroup);

    // Either direct or group chat
    topic_kind!(Chat);

    topic_kind!(Untyped);

    // Inbox topics cannot be automatically registered, they need to be registered separately to account for the expiry time
    topic_kind_no_auto_register!(Inbox);
}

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

// -- SQLite encoding for TopicId --

impl<K: TopicKind> sqlx::Type<Sqlite> for Topic<K> {
    fn type_info() -> <Sqlite as sqlx::Database>::TypeInfo {
        <Vec<u8> as sqlx::Type<Sqlite>>::type_info()
    }
}

impl<K: TopicKind> sqlx::Encode<'_, Sqlite> for Topic<K> {
    fn encode_by_ref(
        &self,
        buf: &mut <Sqlite as sqlx::Database>::ArgumentBuffer,
    ) -> Result<IsNull, BoxDynError> {
        <Vec<u8> as sqlx::Encode<Sqlite>>::encode(self.to_vec(), buf)
    }
}

impl sqlx::Decode<'_, Sqlite> for Topic<kind::Untyped> {
    fn decode(value: <Sqlite as sqlx::Database>::ValueRef<'_>) -> Result<Self, BoxDynError> {
        let bytes = <Vec<u8> as sqlx::Decode<Sqlite>>::decode(value)?;
        let arr: [u8; 32] = bytes.try_into().map_err(|_| "Topic is not 32 bytes")?;
        Ok(Topic::new(arr))
    }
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
pub fn preaccept_log_id(inbox: Topic<kind::Inbox>, sender: crate::DeviceId) -> LogId {
    LogId::from_topic_and_path(inbox.into(), &preaccept_log_path(sender))
}

impl From<Topic<kind::Chat>> for LogId {
    fn from(value: Topic<kind::Chat>) -> Self {
        application_log_id(value.into())
    }
}

impl From<Topic<kind::DeviceGroup>> for LogId {
    fn from(value: Topic<kind::DeviceGroup>) -> Self {
        application_log_id(value.into())
    }
}

impl From<Topic<kind::Inbox>> for LogId {
    fn from(value: Topic<kind::Inbox>) -> Self {
        contact_requests_log_id(value.into())
    }
}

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
#[display("{}", self.id.to_hex())]
#[debug("{}", self)]
pub struct Topic<K: TopicKind> {
    #[deref]
    id: TopicId,

    kind: PhantomData<K>,
}

impl<K: TopicKind> Topic<K> {
    pub(crate) fn new(id: [u8; 32]) -> Self {
        Self {
            id: TopicId::from(id),
            kind: PhantomData::<K>,
        }
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        self.id.as_bytes()
    }

    pub fn to_vec(&self) -> Vec<u8> {
        self.id.as_bytes().to_vec()
    }

    pub fn alias_named(self, name: &str) -> Self {
        self.id.alias_named(name);
        contact_requests_log_id(self.id).alias_named(name);
        application_log_id(self.id).alias_named(name);
        self
    }
}

impl std::str::FromStr for Topic<kind::Untyped> {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(TopicId::from_str(s)?.into())
    }
}

impl Topic<kind::Chat> {
    pub fn random() -> Self {
        let pk = SigningKey::generate().verifying_key();
        Self::new(*pk.as_bytes())
    }

    pub fn from_topic_id(topic_id: TopicId) -> Self {
        Self::new(*topic_id.as_bytes())
    }
}

impl Topic<kind::Inbox> {
    pub fn inbox() -> Self {
        Self::new(rand::random())
    }
}

impl Topic<kind::Untyped> {
    /// Declare the actual type of an Untyped topic.
    pub fn upcast<K: TopicKind>(self) -> Topic<K> {
        Topic::new(*self.id.as_bytes())
    }
}

impl<K: TopicKind> From<Topic<K>> for TopicId {
    fn from(topic: Topic<K>) -> Self {
        topic.id
    }
}

impl From<TopicId> for Topic<kind::Untyped> {
    fn from(id: TopicId) -> Self {
        Topic::new(*id.as_bytes())
    }
}

impl<K: TopicKind> From<Topic<K>> for String {
    fn from(topic: Topic<K>) -> Self {
        topic.to_string()
    }
}

impl TryFrom<String> for Topic<kind::Untyped> {
    type Error = anyhow::Error;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Ok(std::str::FromStr::from_str(&value)?)
    }
}

impl<K: TopicKind> Serialize for Topic<K> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&hex::encode(self.id.as_bytes()))
    }
}

use std::convert::TryInto;

fn to_fixed_size_array<T>(v: Vec<T>) -> Result<[T; 32], String> {
    let boxed_slice = v.into_boxed_slice();
    let boxed_array: Box<[T; 32]> = match boxed_slice.try_into() {
        Ok(ba) => ba,
        Err(o) => Err(format!(
            "Expected a Vec of length {} but it was {}",
            32,
            o.len()
        ))?,
    };
    Ok(*boxed_array)
}

impl<'de, K: TopicKind> Deserialize<'de> for Topic<K> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Vis<K> {
            phantom_data: PhantomData<K>,
        }
        impl<K: TopicKind> serde::de::Visitor<'_> for Vis<K> {
            type Value = Topic<K>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a hex string")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                let bytes: Vec<u8> = hex::decode(v).map_err(serde::de::Error::custom)?;
                let byte_array: [u8; 32] =
                    to_fixed_size_array(bytes).map_err(serde::de::Error::custom)?;

                let topic_id: Topic<K> = Topic::new(byte_array);
                Ok(topic_id)
            }
        }
        deserializer.deserialize_str(Vis {
            phantom_data: PhantomData::<K>,
        })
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
        let inbox = Topic::inbox();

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
            preaccept_log_id(Topic::inbox(), alice)
        );
        assert_ne!(preaccept_log_id(inbox, alice), LogId::from(inbox));
    }

    #[test]
    fn upcast_preserves_bytes() {
        let untyped = Topic::<kind::Untyped>::new(TOPIC_BYTES);
        let chat: Topic<kind::Chat> = untyped.upcast();
        assert_eq!(chat.as_bytes(), &TOPIC_BYTES);
    }

    #[test]
    fn serializes_to_quoted_hex_string() {
        let topic = Topic::<kind::Untyped>::new(TOPIC_BYTES);
        assert_eq!(
            serde_json::to_string(&topic).unwrap(),
            format!("\"{}\"", TOPIC_HEX)
        );
    }
}
