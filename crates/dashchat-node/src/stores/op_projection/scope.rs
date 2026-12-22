use tokio::sync::Mutex;

use super::{Db, OpProjection};
use crate::TopicId;
use crate::stores::SpaceType;

/// Something a reducer asks the engine to do once the operation it is
/// reducing is committed, in the engine's own terms. Running one twice must
/// do no harm: an operation whose commands did not all run is reduced again
/// when it is redelivered, and its reducer must then ask for them again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineCommand {
    /// Hold `topic` as a space of type `space` and join it.
    JoinSpace { topic: TopicId, space: SpaceType },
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
        // Taken for writing at once: a transaction that started by reading
        // fails with "database is locked" when it comes to write after
        // another connection committed, and that would jam the log.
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
