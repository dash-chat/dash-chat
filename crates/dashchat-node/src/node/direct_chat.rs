use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use tokio::sync::{Mutex, Notify, OwnedMutexGuard};
use tokio::task::JoinSet;

use crate::ChatId;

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
