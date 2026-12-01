//! What a running node keeps track of across its chats, and a direct chat
//! both sides requested at once.
//!
//! Each requester created a space, so the chat is spread over two until the
//! side whose space lost the tie has moved its messages into the other one.
//! Only messages move, as edited: a reaction made in the losing space is
//! given up with it.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use tokio::sync::{Notify, OwnedMutexGuard};
use tokio::task::JoinSet;

use super::*;

/// The background tasks that take part in a chat on our behalf, and what
/// they wait on.
#[derive(Clone)]
pub(super) struct DirectChats {
    /// `None` once the node is shut down, when no task may start any more.
    tasks: Arc<Mutex<Option<JoinSet<()>>>>,
    running: Arc<std::sync::Mutex<HashSet<(ChatTask, ChatId)>>>,
    pub(super) space_members_changed: Arc<Notify>,
    admission: Arc<Mutex<()>>,
    profile_pushes: Arc<std::sync::Mutex<HashMap<ChatId, Arc<Mutex<()>>>>>,
    /// Held while moving messages between spaces, so none is moved twice.
    moving: Arc<Mutex<()>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum ChatTask {
    Admission,
    ProfilePush,
}

/// Marks a chat task as running until it ends, however it ends.
struct RunningChatTask {
    running: Arc<std::sync::Mutex<HashSet<(ChatTask, ChatId)>>>,
    key: (ChatTask, ChatId),
}

impl Drop for RunningChatTask {
    fn drop(&mut self) {
        self.running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.key);
    }
}

impl DirectChats {
    pub(super) fn new() -> Self {
        Self {
            tasks: Arc::new(Mutex::new(Some(JoinSet::new()))),
            running: Default::default(),
            space_members_changed: Default::default(),
            admission: Default::default(),
            profile_pushes: Default::default(),
            moving: Default::default(),
        }
    }

    /// Held while admitting someone to a direct chat space, so two
    /// admissions of the same peer do not both add them.
    pub(super) async fn admitting(&self) -> OwnedMutexGuard<()> {
        self.admission.clone().lock_owned().await
    }

    /// Held while pushing a profile to the chat: one push per chat at a time.
    pub(super) async fn pushing_profile_to(&self, chat_id: ChatId) -> OwnedMutexGuard<()> {
        let pushing = self
            .profile_pushes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(chat_id)
            .or_default()
            .clone();
        pushing.lock_owned().await
    }

    /// Run `task` in the background unless one doing the same for the chat
    /// is still running: every resync asks again, and a task can wait for good.
    pub(super) async fn spawn_task(
        &self,
        key: (ChatTask, ChatId),
        task: impl Future<Output = ()> + Send + 'static,
    ) {
        let mut tasks = self.tasks.lock().await;
        let Some(tasks) = tasks.as_mut() else {
            return;
        };
        while let Some(ended) = tasks.try_join_next() {
            if let Err(err) = ended {
                tracing::warn!(?err, "a chat task did not run to its end");
            }
        }
        let running = self.running.clone();
        let newly_running = running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key);
        if !newly_running {
            return;
        }
        let running = RunningChatTask { running, key };
        tasks.spawn(async move {
            let _running = running;
            task.await;
        });
    }

    /// Whether an admission or a profile push is still running or waiting.
    #[cfg(feature = "testing")]
    pub(super) fn has_running_tasks(&self) -> bool {
        !self
            .running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    }

    /// Stop every task, and start none from now on.
    pub(super) async fn shutdown(&self) {
        let tasks = self.tasks.lock().await.take();
        if let Some(mut tasks) = tasks {
            tasks.shutdown().await;
        }
    }
}

/// The two spaces of a direct chat both sides requested, and who gives theirs up.
struct SplitDirectChat {
    winning: DirectChatId,
    losing: DirectChatId,
    loser: DeviceId,
}

impl Node {
    /// Every space the chat in `chat_id` is spread over: both spaces of a
    /// direct chat each side requested, otherwise just the chat's own.
    pub async fn chat_spaces(&self, chat_id: ChatId) -> anyhow::Result<Vec<ChatId>> {
        let Some(peer) = self.projection.direct_chat_peer(chat_id).await? else {
            return Ok(vec![chat_id]);
        };
        let spaces = self.projection.direct_chat_spaces(peer).await?;
        Ok(spaces.into_iter().map(|(space, _)| space).collect())
    }

    /// The space to publish into for the chat in `chat_id`. Once we know our
    /// space of a direct chat lost the tie, that is the other side's, and our
    /// earlier messages are moved there before anything new is written.
    pub(crate) async fn chat_write_target(&self, chat_id: ChatId) -> anyhow::Result<ChatId> {
        let Some(peer) = self.projection.direct_chat_peer(chat_id).await? else {
            return Ok(chat_id);
        };
        let Some(split) = self.split_direct_chat(peer).await? else {
            return Ok(self.direct_chat_id(peer).await?.unwrap_or(chat_id));
        };
        // A read-only node (the push extension) leaves moving messages to the app.
        if split.loser == self.device_id() && !self.config.read_only {
            // Boxed: this rarely-taken path would otherwise bloat the future
            // of every publish, which p2panda's deep futures leave no room for.
            Box::pin(self.move_direct_chat_messages(&split)).await?;
        }
        Ok(split.winning)
    }

    async fn split_direct_chat_in(
        &self,
        chat_id: ChatId,
    ) -> anyhow::Result<Option<SplitDirectChat>> {
        match self.projection.direct_chat_peer(chat_id).await? {
            Some(peer) => self.split_direct_chat(peer).await,
            None => Ok(None),
        }
    }

    async fn split_direct_chat(&self, peer: DeviceId) -> anyhow::Result<Option<SplitDirectChat>> {
        let spaces = self.projection.direct_chat_spaces(peer).await?;
        let Some(winning) = self.direct_chat_id(peer).await? else {
            return Ok(None);
        };
        Ok(spaces
            .into_iter()
            .find(|(space, _)| *space != winning)
            .map(|(losing, loser)| SplitDirectChat {
                winning,
                losing,
                loser,
            }))
    }

    /// Both of us requested contact, so the other's request is their answer
    /// to ours: no acceptance is sent either way. Whoever's space lost the tie
    /// moves over to the other's.
    pub(crate) async fn complete_crossed_request(
        &self,
        peer: DeviceId,
        agent_id: AgentId,
    ) -> anyhow::Result<()> {
        if self.is_accepted_contact(peer).await? {
            return Ok(());
        }
        // Unlike an acceptance, their request does not show ours reached them,
        // so we keep serving the inbox it is on.
        self.register_bootstrap_node(*peer).await?;
        let direct_chat_id = self.known_direct_chat_id(peer).await?;
        self.join_space(direct_chat_id).await?;
        self.notify_topic_subscribed(direct_chat_id.into()).await;
        // Recorded before anything is moved: what is left of the move is
        // resumed for a contact, not for a request that stayed unanswered.
        self.publish_add_contact(agent_id, direct_chat_id).await?;
        let direct_chat_id = self.chat_write_target(direct_chat_id).await?;
        self.spawn_profile_push_once_admitted(direct_chat_id).await;
        self.mark_ack_topic_dirty(direct_chat_id);
        self.drop_moved_direct_chat_space(peer).await
    }

    /// Publish the messages we wrote in our own space of a direct chat again in
    /// the other side's, oldest first and dated as first written. Safe to
    /// repeat: a message already moved is not moved again, and one that could
    /// not be moved is left for the next time.
    async fn move_direct_chat_messages(&self, split: &SplitDirectChat) -> anyhow::Result<()> {
        let _moving = self.direct_chats.moving.lock().await;
        let me = self.device_id();
        let mut already_moved = self.messages_by_timestamp(me, split.winning).await?;
        // Replies name a hash of their target's edit chain; each leads to its copy.
        let mut copies: HashMap<Hash, Hash> = HashMap::new();

        let mut written = vec![];
        let mut edits: HashMap<Hash, (Hash, String)> = HashMap::new();
        let mut deleted: BTreeSet<Hash> = BTreeSet::new();
        for op in self
            .op_store
            .get_log(&me, &LogId::from(split.losing), None)
            .await?
        {
            let Ok(Some(body)) = &op.body else {
                continue;
            };
            match Payload::try_from_body(body) {
                Ok(Payload::Chat(ChatPayload::Message(message))) => {
                    written.push((op.header.clone(), message))
                }
                Ok(Payload::Chat(ChatPayload::EditMessage { message, edit_hash })) => {
                    edits.insert(edit_hash, (op.header.hash(), message));
                }
                Ok(Payload::Chat(ChatPayload::DeleteMessage { hashes })) => deleted.extend(hashes),
                _ => {}
            }
        }

        for (header, mut message) in written {
            let mut chain = vec![header.hash()];
            while let Some((edit, text)) = edits.get(chain.last().expect("never empty")) {
                message.message = text.clone();
                chain.push(*edit);
            }
            if deleted.contains(&header.hash()) {
                continue;
            }
            let written_at = header.extensions.timestamp();
            let moved = already_moved
                .get_mut(&written_at)
                .and_then(VecDeque::pop_front);
            let copy = match moved {
                Some(copy) => copy,
                None => {
                    message.reply = message
                        .reply
                        .map(|target| copies.get(&target).copied().unwrap_or(target));
                    // Without a lamport a copy is placed by its date, among
                    // what the other side wrote meanwhile.
                    message.lamport = 0;
                    match self.move_message(split.winning, message, written_at).await {
                        Ok(copy) => copy,
                        Err(err) => {
                            tracing::warn!(?err, "failed to move a message; leaving it for later");
                            continue;
                        }
                    }
                }
            };
            for hash in chain {
                copies.insert(hash, copy);
            }
        }
        Ok(())
    }

    /// Publish our copy of a message into the space it moves to, with its
    /// media encrypted anew towards that space.
    async fn move_message(
        &self,
        space: DirectChatId,
        mut message: ChatMessageContent,
        written_at: p2panda_core::Timestamp,
    ) -> anyhow::Result<Hash> {
        let topic: TopicId = space.into();
        if let Some(media) = message.media.take() {
            let media = self.load_media(media).await?;
            message.media = Some(self.store_media(topic, SENTINEL_OP_HASH, media).await?);
        }
        let media = message.media.clone();
        let header = self
            .publish_moved_message(topic, message, written_at)
            .await?;
        for item in media.iter().flatten() {
            if let Err(err) = self
                .require_blob_sync()?
                .retag_blob(topic, self.device_id(), header.hash(), item.hash())
                .await
            {
                tracing::warn!(?err, "failed to retag blob after operation creation");
            }
        }
        Ok(header.hash())
    }

    /// The messages `author` wrote in `space`, by when they are dated, oldest
    /// first among those dated alike. A message moved between the spaces of a
    /// direct chat keeps its date, which is what tells its copy.
    async fn messages_by_timestamp(
        &self,
        author: DeviceId,
        space: DirectChatId,
    ) -> anyhow::Result<HashMap<p2panda_core::Timestamp, VecDeque<Hash>>> {
        let mut messages: HashMap<_, VecDeque<Hash>> = HashMap::new();
        for op in self
            .op_store
            .get_log(&author, &LogId::from(space), None)
            .await?
        {
            let Ok(Some(body)) = &op.body else {
                continue;
            };
            if let Ok(Payload::Chat(ChatPayload::Message(_))) = Payload::try_from_body(body) {
                messages
                    .entry(op.header.extensions.timestamp())
                    .or_default()
                    .push_back(op.header.hash());
            }
        }
        Ok(messages)
    }

    /// Whether we already hold the message `header` carries from before its
    /// author moved it into this space of our direct chat.
    pub async fn is_moved_message(&self, space: TopicId, header: &Header) -> anyhow::Result<bool> {
        let author = DeviceId::from(header.verifying_key);
        let Some(split) = self
            .split_direct_chat_in(ChatId::from_topic_id(space))
            .await?
        else {
            return Ok(false);
        };
        if split.winning != ChatId::from_topic_id(space) || split.loser != author {
            return Ok(false);
        }
        let originals = self.messages_by_timestamp(author, split.losing).await?;
        Ok(originals.contains_key(&header.extensions.timestamp()))
    }

    /// Give up the losing space of a direct chat both sides requested, once
    /// nothing we hold of it is missing from the winning one. Until then both
    /// stay, so no message disappears on its way over: one its author never
    /// moves, having deleted it for themself only, keeps the space for good.
    pub(crate) async fn drop_moved_direct_chat_space(&self, peer: DeviceId) -> anyhow::Result<()> {
        let Some(split) = self.split_direct_chat(peer).await? else {
            return Ok(());
        };
        if !self.is_accepted_contact(peer).await? {
            return Ok(());
        }
        let mut moved = self
            .messages_by_timestamp(split.loser, split.winning)
            .await?;
        // The loser keeps writing to its own space until our request reaches it.
        let loser_log_in_winning = self
            .op_store
            .get_log(&split.loser, &LogId::from(split.winning), None)
            .await?;
        if split.loser != self.device_id() && loser_log_in_winning.is_empty() {
            return Ok(());
        }
        for op in self
            .op_store
            .get_log(&split.loser, &LogId::from(split.losing), None)
            .await?
        {
            let Ok(Some(body)) = &op.body else {
                continue;
            };
            let is_message = matches!(
                Payload::try_from_body(body),
                Ok(Payload::Chat(ChatPayload::Message(_)))
            );
            let copy = moved
                .get_mut(&op.header.extensions.timestamp())
                .and_then(VecDeque::pop_front);
            if is_message && copy.is_none() {
                return Ok(());
            }
        }

        tracing::info!(losing = ?split.losing.aliased(), "dropping the direct chat space that lost the tie");
        self.projection.drop_direct_chat_space(split.losing).await?;
        self.leave_space(split.losing).await
    }

    /// Carry on with any direct chat still spread over two spaces, e.g. after
    /// a restart partway through moving its messages.
    pub(crate) async fn resume_split_direct_chats(&self) -> anyhow::Result<()> {
        // A read-only node (the push extension) leaves moving messages to the app.
        if self.config.read_only {
            return Ok(());
        }
        for peer in self.projection.split_direct_chat_peers().await? {
            if !self.is_accepted_contact(peer).await? {
                continue;
            }
            let direct_chat_id = self.known_direct_chat_id(peer).await?;
            self.chat_write_target(direct_chat_id).await?;
            self.drop_moved_direct_chat_space(peer).await?;
        }
        Ok(())
    }
}
