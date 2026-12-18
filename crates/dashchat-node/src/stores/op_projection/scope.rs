use std::collections::BTreeSet;

use p2panda::Hash;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use super::{Db, OpProjection};
use crate::{ChatId, DeviceId, TopicId};

pub(super) const TABLES: &[&str] = &["CREATE TABLE IF NOT EXISTS pending_commands (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        command TEXT NOT NULL
    )"];

/// Something a reducer asks the engine to do once the operation it is
/// reducing is committed. Running one twice must do no harm: a command is
/// run again after a crash between running it and forgetting it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
        let tx = pool.begin().await?;
        Ok(Scope {
            projection: OpProjection {
                db: Db::Tx(std::sync::Arc::new(Mutex::new(Some(tx)))),
            },
            commands: Default::default(),
        })
    }

    /// The commands of committed operations that are not known to have run,
    /// oldest first, each with the id to forget it by.
    pub async fn pending_commands(&self) -> anyhow::Result<Vec<(i64, EngineCommand)>> {
        let rows: Vec<(i64, String)> =
            sqlx::query_as("SELECT id, command FROM pending_commands ORDER BY id")
                .fetch_all(&mut *self.conn().await?)
                .await?;
        rows.into_iter()
            .map(|(id, command)| Ok((id, serde_json::from_str(&command)?)))
            .collect()
    }

    pub async fn forget_command(&self, id: i64) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM pending_commands WHERE id = ?")
            .bind(id)
            .execute(&mut *self.conn().await?)
            .await?;
        Ok(())
    }
}

impl Scope {
    /// Have the engine run `command` after this scope commits.
    pub fn command(&self, command: EngineCommand) {
        self.commands.lock().unwrap().push(command);
    }

    /// Commit what the reducer wrote, together with its commands.
    pub async fn commit(self) -> anyhow::Result<()> {
        let commands = self.commands.into_inner().unwrap();
        for command in &commands {
            sqlx::query("INSERT INTO pending_commands (command) VALUES (?)")
                .bind(serde_json::to_string(command)?)
                .execute(&mut *self.projection.conn().await?)
                .await?;
        }
        let Db::Tx(tx) = &self.projection.db else {
            unreachable!("a scope always holds a transaction");
        };
        let tx = tx.lock().await.take().expect("the scope is still open");
        tx.commit().await?;
        Ok(())
    }
}
