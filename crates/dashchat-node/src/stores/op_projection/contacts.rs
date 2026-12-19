use std::collections::{BTreeMap, HashMap};

use super::{OpProjection, ProjectionError};
use crate::{
    AgentId, ChatId, ChatRef, DeviceId, PendingContactRequest, SystemNotification, Topic, TopicId,
};

pub(super) struct ContactRequestRecord {
    pub(super) requested_at: i64,
    pub(super) expires_at: i64,
    /// The topic the request asks to be answered on.
    pub(super) reply_topic: Option<TopicId>,
}

/// The log on `inbox` in which `sender` writes to the inbox's owner before
/// their contact request is accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreacceptLog {
    pub inbox: Topic<crate::topic::kind::Inbox>,
    pub sender: DeviceId,
}

impl PreacceptLog {
    pub fn path(&self) -> String {
        crate::topic::preaccept_log_path(self.sender)
    }

    pub fn log_id(&self) -> crate::LogId {
        crate::topic::preaccept_log_id(self.inbox, self.sender).into()
    }
}

pub(super) const TABLES: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS contact_requests (
        peer_device_id BLOB NOT NULL,
        chat_id BLOB NOT NULL,
        requester_device_id BLOB NOT NULL,
        requested_at INTEGER,
        expires_at INTEGER,
        reply_topic_id BLOB,
        PRIMARY KEY (peer_device_id, requester_device_id)
    )",
    "CREATE TABLE IF NOT EXISTS accepted_direct_chats (
        peer_device_id BLOB PRIMARY KEY,
        space_id BLOB NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS preaccept_logs (
        inbox_topic_id BLOB NOT NULL,
        sender_device_id BLOB NOT NULL,
        chat_id BLOB NOT NULL,
        PRIMARY KEY (inbox_topic_id, sender_device_id, chat_id)
    )",
    "CREATE TABLE IF NOT EXISTS added_contacts (
        agent_id BLOB PRIMARY KEY,
        direct_chat_id BLOB NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS outgoing_contact_requests (
        peer_device_id BLOB PRIMARY KEY,
        request BLOB NOT NULL,
        timestamp INTEGER NOT NULL
    )",
];

impl OpProjection {
    /// Whether either of us requested contact with the other.
    pub async fn has_contact_request_with(&self, peer: DeviceId) -> anyhow::Result<bool> {
        let row: Option<(i64,)> =
            sqlx::query_as("SELECT 1 FROM contact_requests WHERE peer_device_id = ?")
                .bind(peer)
                .fetch_optional(&mut *self.conn().await?)
                .await?;
        Ok(row.is_some())
    }

    /// Everyone a contact request between us is not accepted with yet.
    pub async fn unaccepted_request_peers(&self) -> anyhow::Result<Vec<DeviceId>> {
        let rows: Vec<(DeviceId,)> = sqlx::query_as(
            "SELECT DISTINCT peer_device_id FROM contact_requests
             WHERE peer_device_id NOT IN (SELECT peer_device_id FROM accepted_direct_chats)",
        )
        .fetch_all(&mut *self.conn().await?)
        .await?;
        Ok(rows.into_iter().map(|(peer,)| peer).collect())
    }

    /// Everyone a contact request between us was accepted with.
    pub async fn accepted_direct_chat_peers(&self) -> anyhow::Result<Vec<DeviceId>> {
        let rows: Vec<(DeviceId,)> =
            sqlx::query_as("SELECT peer_device_id FROM accepted_direct_chats")
                .fetch_all(&mut *self.conn().await?)
                .await?;
        Ok(rows.into_iter().map(|(peer,)| peer).collect())
    }

    /// Every preaccept log between us and `peer`. Normally that is one log,
    /// written by whoever sent the contact request, or two when both of us
    /// requested the other.
    pub async fn preaccept_logs_with(&self, peer: DeviceId) -> anyhow::Result<Vec<PreacceptLog>> {
        let rows: Vec<(Topic<crate::topic::kind::Untyped>, DeviceId)> = sqlx::query_as(
            "SELECT DISTINCT l.inbox_topic_id, l.sender_device_id
             FROM preaccept_logs l
             JOIN contact_requests s ON s.chat_id = l.chat_id
             WHERE s.peer_device_id = ?",
        )
        .bind(peer)
        .fetch_all(&mut *self.conn().await?)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(inbox, sender)| PreacceptLog {
                inbox: inbox.upcast(),
                sender,
            })
            .collect())
    }

    /// The peers we still hold preaccept logs with.
    pub async fn preaccept_peers(&self) -> anyhow::Result<Vec<DeviceId>> {
        let rows: Vec<(DeviceId,)> = sqlx::query_as(
            "SELECT DISTINCT s.peer_device_id
             FROM preaccept_logs l
             JOIN contact_requests s ON s.chat_id = l.chat_id",
        )
        .fetch_all(&mut *self.conn().await?)
        .await?;
        Ok(rows.into_iter().map(|(peer,)| peer).collect())
    }

    /// Stop reading the preaccept logs between us and `peer`, because the
    /// space of our direct chat now holds everything in them. If an
    /// operation still arrives in one of the logs later, that log is read
    /// again.
    pub async fn forget_preaccept_logs(&self, peer: DeviceId) -> anyhow::Result<()> {
        sqlx::query(
            "DELETE FROM preaccept_logs WHERE chat_id IN
             (SELECT chat_id FROM contact_requests WHERE peer_device_id = ?)",
        )
        .bind(peer)
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    /// The space of our direct chat with `peer`, which exists once the
    /// contact request between us was accepted.
    pub async fn accepted_direct_chat(&self, peer: DeviceId) -> anyhow::Result<Option<ChatId>> {
        let row: Option<(Topic<crate::topic::kind::Untyped>,)> =
            sqlx::query_as("SELECT space_id FROM accepted_direct_chats WHERE peer_device_id = ?")
                .bind(peer)
                .fetch_optional(&mut *self.conn().await?)
                .await?;
        Ok(row.map(|(space,)| ChatId::from_topic_id(TopicId::from(space))))
    }

    /// The id that the chat `chat` goes by now. For a direct chat that is its
    /// space once the contact request was accepted, also when `chat` is the
    /// id it went by before. Any other chat goes by `chat` itself.
    pub async fn current_chat_id(&self, chat: ChatId) -> anyhow::Result<ChatId> {
        let Some(peer) = self.direct_chat_peer(chat).await? else {
            return Ok(chat);
        };
        Ok(self.accepted_direct_chat(peer).await?.unwrap_or(chat))
    }

    /// How the chat `chat` is named where its name has to outlive the
    /// acceptance of its contact request.
    pub async fn chat_ref(&self, chat: ChatId) -> anyhow::Result<ChatRef> {
        Ok(match self.direct_chat_peer(chat).await? {
            Some(peer) => ChatRef::Direct(peer),
            None => ChatRef::Group(chat),
        })
    }

    /// The id the operations of the chat that `chat` names live under now.
    pub async fn chat_id_of_ref(
        &self,
        my_device: DeviceId,
        chat: ChatRef,
    ) -> anyhow::Result<ChatId> {
        Ok(match chat {
            ChatRef::Direct(peer) => self
                .accepted_direct_chat(peer)
                .await?
                .unwrap_or_else(|| crate::pending_direct_chat_id(my_device, peer)),
            ChatRef::Group(chat) => chat,
        })
    }

    /// The space of every accepted direct chat, with the device it is with.
    pub async fn direct_chat_spaces(&self) -> anyhow::Result<HashMap<TopicId, DeviceId>> {
        let rows: Vec<(Topic<crate::topic::kind::Untyped>, DeviceId)> =
            sqlx::query_as("SELECT space_id, peer_device_id FROM accepted_direct_chats")
                .fetch_all(&mut *self.conn().await?)
                .await?;
        Ok(rows
            .into_iter()
            .map(|(space, peer)| (TopicId::from(space), peer))
            .collect())
    }

    /// The device our direct chat `chat` is with, if it is a direct chat.
    /// `chat` is either the space of an accepted chat or the id a chat goes
    /// by while its contact request is pending.
    pub async fn direct_chat_peer(&self, chat: ChatId) -> anyhow::Result<Option<DeviceId>> {
        let row: Option<(DeviceId,)> = sqlx::query_as(
            "SELECT peer_device_id FROM accepted_direct_chats WHERE space_id = ?1
             UNION SELECT peer_device_id FROM contact_requests WHERE chat_id = ?1",
        )
        .bind(chat.to_vec())
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        Ok(row.map(|(peer,)| peer))
    }

    // === setters === //

    /// Record the log a preaccept operation sits in, and the pending chat
    /// between its two parties like their contact request does. The two
    /// travel in different logs and either can be reduced first.
    pub(super) async fn claim_preaccept_chat(
        &self,
        my_device: DeviceId,
        inbox: TopicId,
        author: DeviceId,
        op: &crate::PreacceptOp,
    ) -> Result<(), ProjectionError> {
        let recipient = if author == my_device {
            op.peer
        } else {
            my_device
        };
        self.register_contact_request(my_device, author, recipient)
            .await?;
        sqlx::query(
            "INSERT OR IGNORE INTO preaccept_logs (inbox_topic_id, sender_device_id, chat_id) VALUES (?, ?, ?)",
        )
        .bind(inbox.as_bytes().to_vec())
        .bind(author)
        .bind(op.chat_id.to_vec())
        .execute(&mut *self.conn().await?)
        .await
        .map_err(anyhow::Error::from)?;
        Ok(())
    }

    /// The contact request between us and `peer` is accepted, and `space` is
    /// the space of our direct chat from now on.
    ///
    /// Reducing a `ContactRequestAccept` that answers a request leads here,
    /// on both sides: whoever accepted reduces their own. Two requests that
    /// cross do not lead here until one of them is answered that way.
    pub(super) async fn accept_direct_chat(
        &self,
        peer: DeviceId,
        space: ChatId,
    ) -> anyhow::Result<SystemNotification> {
        let chat_id = self.record_accepted_direct_chat(peer, space).await?;
        Ok(SystemNotification::DirectChatAccepted { peer, chat_id })
    }

    /// Record `space` as the space of our direct chat with `peer`, unless one
    /// is recorded already, and return the recorded one.
    ///
    /// What was recorded under the id the chat went by while pending moves to
    /// the space, which the chat goes by from now on. Operations written before
    /// and after the acceptance refer to each other, and they only find each
    /// other under one id.
    pub(super) async fn record_accepted_direct_chat(
        &self,
        peer: DeviceId,
        space: ChatId,
    ) -> anyhow::Result<ChatId> {
        sqlx::query(
            "INSERT OR IGNORE INTO accepted_direct_chats (peer_device_id, space_id) VALUES (?, ?)",
        )
        .bind(peer)
        .bind(space.to_vec())
        .execute(&mut *self.conn().await?)
        .await?;
        let space = self.accepted_direct_chat(peer).await?.unwrap_or(space);
        if let Some(pending) = self.pending_direct_chat(peer).await? {
            sqlx::query("UPDATE OR IGNORE op_references SET topic_id = ? WHERE topic_id = ?")
                .bind(space.to_vec())
                .bind(pending.to_vec())
                .execute(&mut *self.conn().await?)
                .await?;
            let lamport = self.max_chat_lamport(pending.into()).await?;
            self.record_chat_lamport(space.into(), lamport).await?;
        }
        Ok(space)
    }

    /// The id our direct chat with `peer` went by while its contact request
    /// was pending, if either of us requested the other.
    pub(super) async fn pending_direct_chat(
        &self,
        peer: DeviceId,
    ) -> anyhow::Result<Option<ChatId>> {
        let row: Option<(Topic<crate::topic::kind::Untyped>,)> =
            sqlx::query_as("SELECT chat_id FROM contact_requests WHERE peer_device_id = ?")
                .bind(peer)
                .fetch_optional(&mut *self.conn().await?)
                .await?;
        Ok(row.map(|(chat,)| ChatId::from_topic_id(TopicId::from(chat))))
    }

    /// The contacts our devices marked as added, each with the direct chat
    /// its marker names.
    pub async fn added_contacts(&self) -> anyhow::Result<BTreeMap<AgentId, ChatId>> {
        let rows: Vec<(AgentId, Topic<crate::topic::kind::Untyped>)> =
            sqlx::query_as("SELECT agent_id, direct_chat_id FROM added_contacts")
                .fetch_all(&mut *self.conn().await?)
                .await?;
        Ok(rows
            .into_iter()
            .map(|(agent, chat)| (agent, ChatId::from_topic_id(TopicId::from(chat))))
            .collect())
    }

    pub(super) async fn record_added_contact(
        &self,
        agent: AgentId,
        direct_chat: ChatId,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT OR REPLACE INTO added_contacts (agent_id, direct_chat_id) VALUES (?, ?)",
        )
        .bind(agent)
        .bind(direct_chat.to_vec())
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    /// The newest contact request one of our devices sent by scanning
    /// `peer`'s code.
    pub async fn outgoing_contact_request(
        &self,
        peer: DeviceId,
    ) -> anyhow::Result<Option<PendingContactRequest>> {
        let row: Option<(Vec<u8>,)> = sqlx::query_as(
            "SELECT request FROM outgoing_contact_requests WHERE peer_device_id = ?",
        )
        .bind(peer)
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        Ok(row
            .map(|(request,)| p2panda_core::cbor::decode_cbor(&request[..]))
            .transpose()?)
    }

    pub(super) async fn record_outgoing_contact_request(
        &self,
        request: &PendingContactRequest,
        timestamp: u64,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO outgoing_contact_requests (peer_device_id, request, timestamp)
             VALUES (?, ?, ?)
             ON CONFLICT (peer_device_id) DO UPDATE SET
                request = excluded.request, timestamp = excluded.timestamp
             WHERE excluded.timestamp > timestamp",
        )
        .bind(request.device_pubkey)
        .bind(p2panda_core::cbor::encode_cbor(request)?)
        .bind(timestamp as i64)
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    /// The topic the newest contact request `peer` sent us asks to be
    /// answered on.
    pub async fn contact_request_reply_topic(
        &self,
        peer: DeviceId,
    ) -> anyhow::Result<Option<TopicId>> {
        let request = self.contact_request(peer, peer).await?;
        Ok(request.and_then(|request| request.reply_topic))
    }

    /// When the contact request `requester` sent in our direct chat with
    /// `peer` was written, and until when it stands.
    pub(super) async fn contact_request(
        &self,
        peer: DeviceId,
        requester: DeviceId,
    ) -> anyhow::Result<Option<ContactRequestRecord>> {
        type Row = (i64, i64, Option<Topic<crate::topic::kind::Untyped>>);
        let row: Option<Row> = sqlx::query_as(
            "SELECT requested_at, expires_at, reply_topic_id FROM contact_requests WHERE peer_device_id = ? AND requester_device_id = ? AND requested_at IS NOT NULL",
        )
        .bind(peer)
        .bind(requester)
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        Ok(row.map(
            |(requested_at, expires_at, reply_topic)| ContactRequestRecord {
                requested_at,
                expires_at,
                reply_topic: reply_topic.map(TopicId::from),
            },
        ))
    }

    pub(super) async fn record_contact_request(
        &self,
        peer: DeviceId,
        requester: DeviceId,
        requested_at: u64,
        expires_at: u64,
        reply_topic: TopicId,
    ) -> anyhow::Result<()> {
        let requested_at = i64::try_from(requested_at).unwrap_or(i64::MAX);
        sqlx::query(
            "UPDATE contact_requests SET requested_at = ?, expires_at = ?, reply_topic_id = ? WHERE peer_device_id = ? AND requester_device_id = ? AND (requested_at IS NULL OR requested_at < ?)",
        )
        .bind(requested_at)
        .bind(i64::try_from(expires_at).unwrap_or(i64::MAX))
        .bind(reply_topic.as_bytes().to_vec())
        .bind(peer)
        .bind(requester)
        .bind(requested_at)
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    /// Whether two requests crossed: each of us requested the other before
    /// the other's request expired. That accepts nothing yet. One of us two
    /// then answers the other's request with a `ContactRequestAccept`
    /// without being asked, which creates the space and accepts the chat.
    pub async fn requests_crossed(
        &self,
        my_device: DeviceId,
        peer: DeviceId,
    ) -> anyhow::Result<bool> {
        let (Some(mine), Some(theirs)) = (
            self.contact_request(peer, my_device).await?,
            self.contact_request(peer, peer).await?,
        ) else {
            return Ok(false);
        };
        Ok(mine.requested_at <= theirs.expires_at && theirs.requested_at <= mine.expires_at)
    }

    /// Whether an acceptance on `topic` answers the request `requester` sent:
    /// the request may still be accepted, and asked to be answered there.
    pub(super) async fn request_is_answered_on(
        &self,
        my_device: DeviceId,
        peer: DeviceId,
        requester: DeviceId,
        topic: TopicId,
    ) -> anyhow::Result<bool> {
        let request = self.acceptable_request(my_device, peer, requester).await?;
        Ok(request.is_some_and(|request| request.reply_topic == Some(topic)))
    }

    /// The request `requester` sent, when the other of us two may still
    /// accept it. They may not once they wrote a request of their own after
    /// it expired, which has replaced it.
    pub(super) async fn acceptable_request(
        &self,
        my_device: DeviceId,
        peer: DeviceId,
        requester: DeviceId,
    ) -> anyhow::Result<Option<ContactRequestRecord>> {
        let Some(request) = self.contact_request(peer, requester).await? else {
            return Ok(None);
        };
        let acceptor = if requester == my_device {
            peer
        } else {
            my_device
        };
        let replaced = self
            .contact_request(peer, acceptor)
            .await?
            .is_some_and(|later| later.requested_at > request.expires_at);
        Ok((!replaced).then_some(request))
    }

    /// Whether we may still accept the contact request `peer` sent us.
    pub async fn can_accept_request(
        &self,
        my_device: DeviceId,
        peer: DeviceId,
    ) -> anyhow::Result<bool> {
        let request = self.acceptable_request(my_device, peer, peer).await?;
        Ok(request.is_some())
    }

    /// Record a contact request between its requester and recipient, when we
    /// are one of the two, with the id our direct chat goes by until the
    /// request is accepted.
    pub(super) async fn register_contact_request(
        &self,
        my_device: DeviceId,
        requester: DeviceId,
        recipient: DeviceId,
    ) -> anyhow::Result<()> {
        let peer = if requester == my_device {
            recipient
        } else if recipient == my_device {
            requester
        } else {
            return Ok(());
        };
        let chat = crate::pending_direct_chat_id(my_device, peer);
        sqlx::query(
            "INSERT OR IGNORE INTO contact_requests (peer_device_id, chat_id, requester_device_id) VALUES (?, ?, ?)",
        )
        .bind(peer)
        .bind(chat.to_vec())
        .bind(requester)
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(())
    }

    /// Whether `chat` is free to be our direct chat with `peer`: it is not a
    /// group chat, and not a direct chat with someone else.
    pub async fn can_be_direct_chat_with(
        &self,
        peer: DeviceId,
        chat: ChatId,
    ) -> anyhow::Result<bool> {
        let claimed = self
            .direct_chat_peer(chat)
            .await?
            .is_some_and(|known_peer| known_peer != peer);
        Ok(!claimed && !self.is_group_chat(chat).await?)
    }

    /// Record the space of a contact's direct chat from our own contact
    /// marker, which is published once the contact request was accepted.
    pub(super) async fn register_contact_direct_chat(
        &self,
        peer: DeviceId,
        space: ChatId,
    ) -> anyhow::Result<()> {
        if self.can_be_direct_chat_with(peer, space).await? {
            self.record_accepted_direct_chat(peer, space).await?;
        }
        Ok(())
    }
}
