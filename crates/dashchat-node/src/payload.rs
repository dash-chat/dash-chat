use dashchat_utils::SeqNum;
use p2panda::Hash;
use p2panda::operation::Header;
use p2panda_core::Body;
use p2panda_core::cbor::{DecodeError, EncodeError, decode_cbor, encode_cbor};
use serde::{Deserialize, Serialize};

use std::collections::{BTreeMap, BTreeSet};

use crate::chat::ChatId;
use crate::topic::{Topic, kind};
use crate::{
    AgentId, AsBody, Cbor, ChatMessageContent, ChatReaction, DeviceId, OpReference, Sealed,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,

    #[serde(default)]
    pub surname: Option<String>,
    pub avatar: Option<String>,
    #[serde(default)]
    pub about: Option<String>,
}

impl Profile {
    /// Return the display name as "<name> <surname>" when a non-empty surname
    /// exists, otherwise just "<name>".
    pub fn full_name(&self) -> String {
        match self.surname {
            Some(ref surname) if !surname.is_empty() => format!("{} {}", self.name, surname),
            _ => self.name.clone(),
        }
    }
}

/// What travels on an inbox topic: an [`InboxPlaintext`] only its sender and
/// the device it is addressed to can read. Inboxes are not spaces, so nothing
/// else encrypts them.
pub type InboxPayload = Sealed<InboxPlaintext>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum InboxPlaintext {
    /// Invites the recipient to add the sender as a contact. `reply_topic` is a
    /// private inbox the sender created for this exchange; the recipient sends
    /// its `ContactRequestAccept` there rather than on the (possibly shared)
    /// advertised inbox, so other scanners of the same QR code never see it.
    /// `agent_id` is the sender's agent id; the recipient records it against the
    /// op author (device_pubkey). No space exists for the direct chat yet: the
    /// recipient creates it when accepting. Until then the chat goes by
    /// [`crate::pending_direct_chat_id`]. The request stands until
    /// `expires_at`, in microseconds like an operation's timestamp. If the
    /// recipient writes a request back by then, the two cross: one of the
    /// two accepts the other's without being asked, see
    /// `ContactRequestAccept`.
    ContactRequest {
        profile: Profile,
        /// The sender's spaces key bundle. It has to travel here: p2panda only
        /// links a member's own key bundle log to us after a shared space
        /// operation, and we need the bundle before we can create one.
        keybundle: p2panda::spaces::Member,
        agent_id: AgentId,
        reply_topic: Topic<kind::Inbox>,
        expires_at: u64,
    },
    /// Sent by the inbox owner back to the scanner over the scanner's private
    /// reply topic, carrying the owner's profile so the scanner learns it
    /// immediately rather than waiting for chat sync. `agent_id` is the
    /// owner's agent id; the scanner records it against the op author
    /// (device_pubkey), a step toward dropping `agent_id` from the QR code.
    /// `direct_chat_id` is the space the owner created for their direct chat
    /// with the scanner, with both of them in it.
    ///
    /// This is the one message that accepts a contact request. When each of
    /// the two requested the other, one of them still sends it, in answer to
    /// the other's request, and nothing answers their own.
    ContactRequestAccept {
        profile: Profile,
        keybundle: p2panda::spaces::Member,
        agent_id: AgentId,
        direct_chat_id: ChatId,
    },
    /// A chat operation written into a direct chat before its contact request
    /// was accepted. It lives in the sender's preaccept log of the recipient's
    /// inbox (see [`crate::topic::preaccept_log_path`]), since the chat has no
    /// space yet.
    Preaccept {
        /// The [`Payload::Chat`] exactly as the sender encoded it, so that it
        /// keeps its [`OpReference`] once republished into the space.
        #[serde(with = "serde_bytes")]
        payload: Vec<u8>,
    },
}

impl Cbor for InboxPlaintext {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupInfo {
    pub name: String,
    pub description: Option<String>,
    pub image: Option<String>,
}

// TODO: consolidate into something else
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum ChatPayload {
    /// Instructs the recipient to subscribe to the group chat topic.
    /// This is only sent in direct chat messages.
    /// It's invalid to send in a group chat, because you must be
    /// contacts with the recipient for this to be actionable.
    ///
    /// The reason for including this message in the ChatPayload
    /// is that it can only be sent to contacts, and we want it to be
    /// long-lasting, so using an Inbox is not an option.
    ///
    /// OPTIMIZATION: include a message in the group chat
    /// which instructs anyone who is a contact of this person to send them
    /// this JoinGroup message 1:1, to increase their ability to receive it.
    JoinGroup {
        chat_id: ChatId,
        /// The Create or Add operation in `chat_id` that adds the invitee
        add_member_operation_hash: Hash,
    },

    Message(ChatMessageContent),

    /// Edits the text content of a previously-sent message.
    ///
    /// `target` refers to the operation being edited, which must be either a
    /// `Message` or another `EditMessage` (edits can be chained). Only the text
    /// is editable — media attachments on the original message are preserved and
    /// cannot be changed. Edits must form a linear chain: an edit cannot target
    /// a message which already has another edit pointing at it.
    EditMessage {
        message: String,
        target: OpReference,
    },

    /// Deletes a previously-sent message for everyone.
    ///
    /// `targets` is the complete edit chain of the message being deleted: the
    /// original `Message` operation plus every `EditMessage` in its chain (a
    /// single reference when the message was never edited). Processing a delete
    /// tombstones every referenced operation so its payload is dropped and
    /// never stored or synced again. Deletes are validated on both sides; see
    /// [`DeleteError`](crate::chat::DeleteError).
    DeleteMessage {
        targets: BTreeSet<OpReference>,
    },

    Reaction(ChatReaction),

    GroupInfo(GroupInfo),

    /// The author's current profile, published into every chat they are in
    /// so that it reaches exactly the people who can already see their
    /// messages. The profile belongs to the author's agent; the latest by
    /// operation timestamp across all chats and devices wins.
    SetProfile(Profile),

    /// Used to tell other group members about agents they may not know about
    /// (typically because they aren't contacts), so they can attribute those
    /// agents' profiles and messages to them. The inviter publishes this on
    /// behalf of any agents they add, since a newly-added member may be offline
    /// and can't introduce themselves until they come online.
    ///
    /// The mapping is from each member's device_id (which is what appears in the
    /// group's auth extensions) to its agent_id.
    ///
    /// TODO: this will be unnecessary once device groups are implemented,
    /// because AgentIds will be added to groups directly, so everyone will already know
    /// the AgentIds to subscribe to.
    ///
    /// XXX: even though this is going away, it's worth noting that the device_id -> agent_id
    /// mapping MUST come from the agent itself, not from some third party, so this is quite
    /// wrong from a security standpoint. Side note, maybe we should save the signing key of the
    /// AgentId so that any operation that defines a device mapping can be signed by both the
    /// Agent and the Device.
    IntroduceAgents {
        agents: BTreeMap<DeviceId, AgentId>,
    },

    /// Delivery acknowledgement: records, per author, the latest operation on
    /// this chat topic that the acker has processed. Acks are delta-encoded:
    /// each `MessageAck` only contains entries that changed since the acker's
    /// previous one, so the acker's full map is the fold, in order, of all
    /// their `MessageAck` operations. Acking an operation covers everything
    /// at or below its `seq` in that author's log. `MessageAck` operations
    /// themselves are never acked.
    MessageAck {
        acks: BTreeMap<DeviceId, AckedOp>,
    },
}

impl ChatPayload {
    /// Whether someone may write this to us before the contact request
    /// between us is accepted: what a person writes in a chat, and nothing
    /// that makes the reader join, fetch or record something.
    pub fn allowed_before_accept(&self) -> bool {
        matches!(
            self,
            Self::Message(_)
                | Self::EditMessage { .. }
                | Self::DeleteMessage { .. }
                | Self::Reaction(_)
        )
    }
}

/// An entry in a [`ChatPayload::MessageAck`] map. `seq` duplicates the
/// referenced operation's seq_num so receivers can do coverage checks without
/// resolving `reference` against a log they may not have fully synced yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AckedOp {
    pub reference: OpReference,
    pub seq: SeqNum,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReadMessagesPayload {
    pub chat_id: ChatId,
    pub messages: Vec<OpReference>,
}

/// Deletes a previously-sent message only for the author's own device group.
///
/// Unlike `DeleteMessage` (delete for everyone), this lives in the private
/// device group topic, so it is only ever seen by the author's own devices and
/// syncs the deletion between them. It names the *original* message
/// (`message`), not the whole edit chain as `DeleteMessage` does: a
/// delete-for-me may target another author's message, who can keep editing it
/// afterwards, so no set captured at delete time stays complete. Instead
/// the receiver tombstones the named operation and walks its edits forward, and
/// any edit arriving afterwards is tombstoned transitively.
/// [`Node::delete_message_for_me`](crate::Node::delete_message_for_me) resolves
/// whatever hash the caller names back to the root, falling back to the named
/// operation only when its body is already gone — in which case it has no
/// chain left to walk. `chat_id` identifies the chat topic
/// the message lives in, since the delete itself is stored in a different
/// topic. Processing never scrubs the shared chat mailbox — the message remains
/// visible to the other chat participants.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeleteForMePayload {
    pub chat_id: ChatId,
    pub message: OpReference,
}

/// Recorded by the scanner the moment it sends a contact request, before it
/// knows the owner's agent id (the QR code no longer carries it). Keyed on
/// the owner's device pubkey — the only identity the scanner has at that
/// point — so the UI can show a "waiting for profile" placeholder chat.
/// Superseded by the `AddContact` marker once the owner's ack arrives and
/// the device -> agent mapping is known.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PendingContactRequest {
    pub device_pubkey: DeviceId,
    #[serde(default)]
    pub profile_name: String,
    pub direct_chat_topic_id: ChatId,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum DeviceGroupPayload {
    /// My own profile, the record of truth that my devices share. The copies
    /// in [`ChatPayload::SetProfile`] are how it reaches other people.
    SetProfile(Profile),
    AddContact {
        agent_id: AgentId,
        direct_chat_topic_id: ChatId,
        /// The contact's device that the direct chat is with. With it the
        /// marker says whose chat `direct_chat_topic_id` is by itself,
        /// whatever was replayed before it. Markers written before it
        /// existed do not carry it.
        #[serde(default)]
        device_pubkey: Option<DeviceId>,
    },
    PendingContactRequest(PendingContactRequest),
    RejectContactRequest(AgentId),
    BlockAgent(AgentId),
    UnblockAgent(AgentId),
    ReadMessages(ReadMessagesPayload),
    DeleteForMe(DeleteForMePayload),
    ReportContact(ReportContactPayload),
}

/// Records that this device reported a contact to one or more mailboxes.
///
/// Written only after at least one mailbox accepted the report, so the presence
/// of the operation is proof a report was delivered. It lives in the private
/// device group topic: it syncs the record across the reporter's own devices
/// and is never seen by the reported contact. Reporting is always available —
/// each report produces another operation, and the UI renders one bubble per
/// operation at its timestamp rather than collapsing them into a "reported"
/// flag.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReportContactPayload {
    pub agent_id: AgentId,
    pub device_ids: Vec<DeviceId>,
    /// Ids of the mailboxes that accepted this report.
    pub mailbox_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum Payload {
    /// Data sent to someone who is not your contact
    Inbox(InboxPayload),

    /// Group chat data, including direct 1:1 chats
    Chat(ChatPayload),

    /// Data only seen within your private device group.
    /// No other person sees these.
    DeviceGroup(DeviceGroupPayload),
}

impl Cbor for Payload {}
impl AsBody for Payload {}

impl From<InboxPayload> for Payload {
    fn from(payload: InboxPayload) -> Self {
        Payload::Inbox(payload)
    }
}

impl From<ChatPayload> for Payload {
    fn from(payload: ChatPayload) -> Self {
        Payload::Chat(payload)
    }
}

impl From<DeviceGroupPayload> for Payload {
    fn from(payload: DeviceGroupPayload) -> Self {
        Payload::DeviceGroup(payload)
    }
}

pub fn encode_gossip_message(header: &Header, body: Option<&Body>) -> Result<Vec<u8>, EncodeError> {
    encode_cbor(&(header.encode(), body.map(|body| body.to_bytes())))
}

pub fn decode_gossip_message(bytes: &[u8]) -> Result<(Vec<u8>, Option<Vec<u8>>), DecodeError> {
    decode_cbor(bytes)
}

mod sqlx_impls {

    use super::Profile;
    use p2panda_core::cbor::{decode_cbor, encode_cbor};
    use sqlx::*;
    use sqlx::{Sqlite, encode::IsNull, error::BoxDynError};

    impl sqlx::Type<Sqlite> for Profile {
        fn type_info() -> <Sqlite as sqlx::Database>::TypeInfo {
            <Vec<u8> as sqlx::Type<Sqlite>>::type_info()
        }
    }

    impl sqlx::Encode<'_, Sqlite> for Profile {
        fn encode_by_ref(
            &self,
            buf: &mut <Sqlite as sqlx::Database>::ArgumentBuffer,
        ) -> Result<IsNull, BoxDynError> {
            let bytes = encode_cbor(self)?;
            <Vec<u8> as sqlx::Encode<Sqlite>>::encode(bytes, buf)
        }
    }

    impl sqlx::Decode<'_, Sqlite> for Profile {
        fn decode(value: <Sqlite as sqlx::Database>::ValueRef<'_>) -> Result<Self, BoxDynError> {
            let bytes = <Vec<u8> as sqlx::Decode<Sqlite>>::decode(value)?;
            Ok(decode_cbor(bytes.as_slice())?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A contact marker written before it named the contact's device still
    /// decodes, and one that names it reads the same to code from before.
    #[test]
    fn a_contact_marker_decodes_with_and_without_the_device() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "type", content = "payload")]
        enum MarkerWithoutDevice {
            AddContact {
                agent_id: AgentId,
                direct_chat_topic_id: ChatId,
            },
        }
        let agent_id = AgentId::from(p2panda::SigningKey::generate().verifying_key());
        let direct_chat_topic_id = ChatId::random();
        let device = DeviceId::from(p2panda::SigningKey::generate().verifying_key());
        let old = MarkerWithoutDevice::AddContact {
            agent_id,
            direct_chat_topic_id,
        };

        let decoded: DeviceGroupPayload = decode_cbor(&encode_cbor(&old).unwrap()[..]).unwrap();
        assert_eq!(
            decoded,
            DeviceGroupPayload::AddContact {
                agent_id,
                direct_chat_topic_id,
                device_pubkey: None,
            }
        );

        let new = DeviceGroupPayload::AddContact {
            agent_id,
            direct_chat_topic_id,
            device_pubkey: Some(device),
        };
        let read_by_old: MarkerWithoutDevice =
            decode_cbor(&encode_cbor(&new).unwrap()[..]).unwrap();
        assert_eq!(read_by_old, old);
    }
}
