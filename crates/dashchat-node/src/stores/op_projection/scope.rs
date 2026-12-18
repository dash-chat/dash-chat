use std::collections::BTreeSet;

use p2panda::Hash;
use tokio::sync::Mutex;

use super::{Db, OpProjection};
use crate::stores::SpaceType;
use crate::{ChatId, DeviceId, MediaBundle, SystemNotification, TopicId};

/// Something a reducer asks the engine to do once the operation it is
/// reducing is committed, in the engine's own terms: topics, stored
/// operations, keys and blobs. Running one twice must do no harm: an
/// operation whose commands did not all run is reduced again when it is
/// redelivered, and its reducer must then ask for them again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineCommand {
    /// Drop the stored bodies of these operations of `topic`.
    DropBodies {
        topic: TopicId,
        hashes: BTreeSet<Hash>,
    },
    /// Hold `topic` as a space of type `space` and join it.
    JoinSpace { topic: TopicId, space: SpaceType },
    /// Keep a key bundle, which adding its owner to a space takes.
    SaveKeybundle { keybundle: p2panda::spaces::Member },
    /// Fetch the blobs of `media`, which the operation `op` that `author`
    /// wrote in `topic` names.
    FetchMedia {
        topic: TopicId,
        author: DeviceId,
        op: Hash,
        media: MediaBundle,
    },
}

/// Something of the application's own that follows from an operation once
/// it is committed. Like an [`EngineCommand`], it must do no harm when run
/// twice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FollowUp {
    /// Accept `peer`'s contact request if it crossed ours and answering falls
    /// to us.
    AnswerCrossedRequests { peer: DeviceId },
    /// Have the message acknowledgement of `chat` published: it holds
    /// something of someone else's that we have not acknowledged.
    MarkAckDirty { chat: ChatId },
    /// Publish into our direct chat with `peer` what we wrote for it before
    /// it was accepted, if anything is left to publish.
    ReplayPreaccept { peer: DeviceId },
    /// Do what follows the contact request between us and `peer` being
    /// accepted.
    CompleteAcceptedContact { peer: DeviceId },
}

/// What became of an operation that was reduced without an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Applied,
    /// The operation is tombstoned: its body is to be dropped, not shown.
    Tombstoned,
    /// The operation is an edit that breaks the rules for edits.
    IgnoredEdit,
}

pub struct Reduced {
    pub events: Vec<SystemNotification>,
    pub outcome: Outcome,
    /// The chat whose messages may read differently now.
    pub changed_chat: Option<crate::ChatRef>,
}

/// What a reducer works through while one operation is reduced: the
/// projection inside one transaction, and the commands to hand to the engine
/// if that transaction commits. Dropping a scope rolls everything back.
#[derive(derive_more::Deref)]
pub struct Scope {
    #[deref]
    projection: OpProjection,
    commands: std::sync::Mutex<Vec<EngineCommand>>,
    follow_ups: std::sync::Mutex<Vec<FollowUp>>,
}

impl OpProjection {
    pub async fn begin(&self) -> anyhow::Result<Scope> {
        let Db::Pool(pool) = &self.db else {
            anyhow::bail!("a scope can not be opened inside a scope");
        };
        // Taken for writing at once: scopes of different topics run side by
        // side, and one that started by reading could not write after another
        // committed.
        let tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        Ok(Scope {
            projection: OpProjection {
                db: Db::Tx(std::sync::Arc::new(Mutex::new(Some(tx)))),
            },
            commands: Default::default(),
            follow_ups: Default::default(),
        })
    }
}

impl Scope {
    /// Have the engine run `command` after this scope commits.
    pub fn command(&self, command: EngineCommand) {
        self.commands.lock().unwrap().push(command);
    }

    /// Have the application do `follow_up` after this scope commits and its
    /// commands have run.
    pub fn follow_up(&self, follow_up: FollowUp) {
        self.follow_ups.lock().unwrap().push(follow_up);
    }

    /// Commit what the reducer wrote, and return its commands for the engine
    /// to run and what the application does after them.
    pub async fn commit(self) -> anyhow::Result<(Vec<EngineCommand>, Vec<FollowUp>)> {
        let Db::Tx(tx) = &self.projection.db else {
            unreachable!("a scope always holds a transaction");
        };
        let tx = tx.lock().await.take().expect("the scope is still open");
        tx.commit().await?;
        Ok((
            self.commands.into_inner().unwrap(),
            self.follow_ups.into_inner().unwrap(),
        ))
    }
}
