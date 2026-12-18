pub mod blob_crypto;
pub mod blob_sync;
mod chat;
mod contact;
mod error;
mod filesystem;
mod header_serde;
mod network_change_notifier;
pub mod node;
mod payload;
mod sealed;
mod secret;
pub mod stores;
mod sync;
pub mod topic;
mod topic_op;
pub mod util;

mod id;
pub mod mailbox;
pub mod membership;
mod online_peers;
mod op_reference;

pub mod compat;
#[cfg(feature = "testing")]
pub mod testing;

pub use aliased::Aliasing;
pub use dashchat_utils::SeqNum;

// `SeqNum` is shared with the mailbox layer via `dashchat-utils`, which cannot
// depend on p2panda; this fails to compile if the two ever diverge in width.
const _: fn(p2panda_core::SeqNum) -> SeqNum = std::convert::identity;

pub use crate::sync::NodeBlobSource;
pub use chat::*;
pub use contact::AddContactQrCode;
pub use error::{
    AddContactError, AddContactResult, DeleteMessageError, EditMessageError, Error,
    RemoveGroupMemberError, SendMessageError,
};
pub use id::*;
pub use node::{Node, NodeConfig, Notification, OpNotification, SystemNotification};
pub use online_peers::OnlinePeers;
pub use op_reference::{HashFnId, OpReference};
pub use p2panda::SigningKey;
pub use p2panda_spaces::ActorId;
pub use payload::*;
pub use sealed::{SealContext, SealError, Sealed};
pub use secret::Secret;
pub use stores::{
    EditView, MessageCursor, MessagePlace, MessageView, MessagesPage, SpaceType, TopicType,
};
pub use topic::{Topic, TopicId};
pub use topic_op::*;

pub trait Cbor: serde::Serialize + serde::de::DeserializeOwned {
    fn as_bytes(&self) -> Result<Vec<u8>, p2panda_core::cbor::EncodeError> {
        p2panda_core::cbor::encode_cbor(&self)
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self, p2panda_core::cbor::DecodeError> {
        p2panda_core::cbor::decode_cbor(bytes)
    }
}

pub trait AsBody: Cbor {
    fn try_into_body(&self) -> Result<p2panda_core::Body, p2panda_core::cbor::EncodeError> {
        let bytes = self.as_bytes()?;
        Ok(p2panda_core::Body::from_bytes(bytes.as_slice()))
    }

    fn try_from_body(body: &p2panda_core::Body) -> Result<Self, p2panda_core::cbor::DecodeError> {
        Self::from_bytes(body.to_bytes().as_slice())
    }

    fn try_from_body_opt(
        body: Option<&p2panda_core::Body>,
    ) -> Result<Option<Self>, p2panda_core::cbor::DecodeError> {
        body.map(|body| Self::try_from_body(body)).transpose()
    }
}
