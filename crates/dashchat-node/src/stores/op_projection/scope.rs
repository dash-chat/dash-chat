use std::collections::BTreeSet;

use p2panda::Hash;
use tokio::sync::Mutex;

use super::{Db, OpProjection};
use crate::{ChatId, DeviceId, MediaBundle, SystemNotification, TopicId};

/// Something a reducer asks the engine to do once the operation it is
/// reducing is committed. Running one twice must do no harm: an operation
/// whose commands did not all run is reduced again when it is redelivered,
/// and its reducer must then ask for them again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineCommand {
    /// Drop the stored bodies of these operations of `topic`, which the
    /// projection now holds tombstones for.
    EnforceTombstones {
        topic: TopicId,
        hashes: BTreeSet<Hash>,
    },
    /// Join the group chat we were invited to.
    JoinGroup { chat_id: ChatId },
    /// Keep the key bundle a contact request or its acceptance carried.
    SaveKeybundle { keybundle: p2panda::spaces::Member },
    /// Accept `peer`'s contact request if it crossed ours and answering falls
    /// to us.
    AnswerCrossedRequests { peer: DeviceId },
    /// Fetch the media of the message `op`, which `author` wrote in `topic`.
    FetchMedia {
        topic: TopicId,
        author: DeviceId,
        op: Hash,
        media: MediaBundle,
    },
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
        })
    }
}

impl Scope {
    /// Have the engine run `command` after this scope commits.
    pub fn command(&self, command: EngineCommand) {
        self.commands.lock().unwrap().push(command);
    }

    /// Commit what the reducer wrote, and return its commands for the engine
    /// to run.
    pub async fn commit(self) -> anyhow::Result<Vec<EngineCommand>> {
        let Db::Tx(tx) = &self.projection.db else {
            unreachable!("a scope always holds a transaction");
        };
        let tx = tx.lock().await.take().expect("the scope is still open");
        tx.commit().await?;
        Ok(self.commands.into_inner().unwrap())
    }
}
