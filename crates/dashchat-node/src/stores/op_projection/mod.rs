use derive_more::derive::{Deref, From};
use p2panda::Hash;
use p2panda::streams::ProcessedOperation;
use sqlx::pool::PoolConnection;
use sqlx::{Sqlite, SqliteConnection, SqlitePool, Transaction};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::Payload;

mod acks;
mod contacts;
mod groups;
mod messages;
mod profiles;
mod reduce;
mod scope;

pub use contacts::PreacceptLog;
pub use messages::TombstoneReason;
pub use scope::{EngineCommand, Scope};

// TODO: rework this not as migrations, but as a single schema that, when changed,
//       triggers a re-projection of the db.
const TABLES: [&[&str]; 5] = [
    profiles::TABLES,
    groups::TABLES,
    messages::TABLES,
    acks::TABLES,
    contacts::TABLES,
];

fn operation_timestamp(operation: &ProcessedOperation<Payload>) -> u64 {
    operation.processed().header().extensions.timestamp().into()
}

/// The [`OpProjection`] is a projection of the [`crate::stores::OpStore`] that is used to make streamlined queries.
/// It only contains data already present in the operations, just reshaped to be more queryable.
///
/// - Writes only occur in the [`Self::reduce`] method.
/// - The projection is populated by streaming operations through [`Self::reduce`].
/// - The projection can be purged and rebuilt by replaying operation streams.
/// - If a log is partially purged, the OpProjection can be deleted and the streams replayed from their new starting point.
/// - To achieve ACID compliance:
///   - every write must be idempotent in case operations need to be replayed.
///   - every write must be deterministic: e.g. a write cannot depend on [`crate::stores::LocalStore`] state.
#[derive(Clone)]
pub struct OpProjection {
    db: Db,
}

/// Where the projection reads and writes: the pool, one statement at a time,
/// or the transaction of the operation being reduced (see [`Scope`]).
#[derive(Clone)]
enum Db {
    Pool(SqlitePool),
    Tx(Arc<Mutex<Option<Transaction<'static, Sqlite>>>>),
}

enum Conn {
    Pool(PoolConnection<Sqlite>),
    Tx(OwnedMutexGuard<Option<Transaction<'static, Sqlite>>>),
}

impl Deref for Conn {
    type Target = SqliteConnection;

    fn deref(&self) -> &SqliteConnection {
        match self {
            Conn::Pool(conn) => conn,
            Conn::Tx(tx) => tx.as_ref().expect("the scope is still open"),
        }
    }
}

impl DerefMut for Conn {
    fn deref_mut(&mut self) -> &mut SqliteConnection {
        match self {
            Conn::Pool(conn) => conn,
            Conn::Tx(tx) => tx.as_mut().expect("the scope is still open"),
        }
    }
}

impl OpProjection {
    pub async fn new(pool: SqlitePool) -> anyhow::Result<Self> {
        for sql in TABLES.into_iter().flatten() {
            sqlx::query(*sql).execute(&pool).await?;
        }

        let projection = Self { db: Db::Pool(pool) };
        Ok(projection)
    }

    /// A connection for one statement. Never held across another call into
    /// the projection: inside a [`Scope`] there is only the one.
    async fn conn(&self) -> anyhow::Result<Conn> {
        Ok(match &self.db {
            Db::Pool(pool) => Conn::Pool(pool.acquire().await?),
            Db::Tx(tx) => Conn::Tx(tx.clone().lock_owned().await),
        })
    }
}

fn hash_from_db(bytes: Vec<u8>) -> anyhow::Result<Hash> {
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("op_hash is not 32 bytes"))?;
    Ok(Hash::from_bytes(arr))
}

#[derive(Debug)]
pub enum ProjectionError {
    InvalidOp(String),
    Any(anyhow::Error),
}

impl ProjectionError {
    pub fn invalid(msg: impl Into<String>) -> Self {
        Self::InvalidOp(msg.into())
    }
}

impl From<anyhow::Error> for ProjectionError {
    fn from(error: anyhow::Error) -> Self {
        Self::Any(error)
    }
}

#[derive(Clone, Deref, From)]
#[deprecated = "XXX: this is temporary only until we properly implement projections of operations. Until then we grab data directly from the node."]
pub struct BadUseOfNode(crate::Node);

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use dashchat_utils::SeqNum;
    use std::collections::HashMap;

    use super::*;
    use crate::{
        AckedOp, AgentId, ChatId, ChatRef, DeviceId, HashFnId, OpReference, Profile, Topic,
        TopicId, stores::create_sqlite_pool, topic::kind,
    };

    fn agent(n: u8) -> AgentId {
        AgentId::from(crate::ActorId::from(
            p2panda::SigningKey::from_bytes(&[n; 32]).verifying_key(),
        ))
    }

    fn device(n: u8) -> DeviceId {
        DeviceId::from(p2panda::SigningKey::from_bytes(&[n; 32]).verifying_key())
    }

    fn hash_reference(hash: Hash) -> OpReference {
        OpReference {
            hash_fn: HashFnId::ContentV1,
            digest: hash.as_bytes().to_vec(),
        }
    }

    async fn record_reference(
        db: &OpProjection,
        topic: TopicId,
        hash: Hash,
        seq: SeqNum,
    ) -> OpReference {
        let reference = hash_reference(hash);
        sqlx::query(
            "INSERT INTO op_references (topic_id, op_hash, hash_fn, digest, seq_num)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(topic.as_bytes().to_vec())
        .bind(hash.as_bytes().to_vec())
        .bind(reference.hash_fn as u8)
        .bind(reference.digest.clone())
        .bind(seq as i64)
        .execute(&mut *db.conn().await.unwrap())
        .await
        .unwrap();
        reference
    }

    async fn projection() -> OpProjection {
        let dir = tempfile::tempdir().unwrap();
        let pool = create_sqlite_pool(
            dir.path().join("op_projection.db"),
            &sqlite_gate::SqliteGate::default(),
        )
        .await
        .unwrap()
        .pool()
        .clone();
        // Keep the tempdir alive for the duration of the pool by leaking it; the
        // OS reclaims it when the test process exits.
        std::mem::forget(dir);
        OpProjection::new(pool).await.unwrap()
    }

    fn profile(name: &str) -> Profile {
        Profile {
            name: name.into(),
            surname: None,
            avatar: None,
            about: None,
        }
    }

    #[tokio::test]
    async fn a_scope_keeps_what_it_wrote_only_when_committed() {
        let db = projection().await;
        let chat = ChatId::random();
        let command = EngineCommand::JoinSpace {
            topic: chat.into(),
            space: crate::stores::SpaceType::GroupChat,
        };

        let scope = db.begin().await.unwrap();
        scope.mark_group_as_group_chat(chat).await.unwrap();
        scope.command(command.clone());
        assert!(scope.is_group_chat(chat).await.unwrap());
        drop(scope);
        assert!(!db.is_group_chat(chat).await.unwrap());

        let scope = db.begin().await.unwrap();
        scope.mark_group_as_group_chat(chat).await.unwrap();
        scope.command(command.clone());
        assert_eq!(scope.commit().await.unwrap(), vec![command]);
        assert!(db.is_group_chat(chat).await.unwrap());
    }

    #[tokio::test]
    async fn test_contact_marker_records_a_direct_chat_no_request_named() {
        let db = projection().await;
        let (peer, chat) = (device(10), ChatId::from_topic_id([7; 32].into()));

        db.register_contact_direct_chat(peer, chat).await.unwrap();

        assert_eq!(db.direct_chat_peer(chat).await.unwrap(), Some(peer));
    }

    /// A chat is named by its peer before its request is accepted and after,
    /// whichever id its operations live under, also when all that is known
    /// of it is our contact marker.
    #[tokio::test]
    async fn test_direct_chat_is_named_by_its_peer_through_the_acceptance() {
        let db = projection().await;
        let (me, peer, marked) = (device(1), device(10), device(11));
        let space = ChatId::from_topic_id([7; 32].into());
        let marked_space = ChatId::from_topic_id([8; 32].into());
        let group = ChatId::from_topic_id([9; 32].into());
        let named = ChatRef::Direct(peer);

        db.register_contact_request(me, me, peer).await.unwrap();
        let pending = crate::pending_direct_chat_id(me, peer);
        assert_eq!(db.chat_ref(pending).await.unwrap(), named);
        assert_eq!(db.chat_id_of_ref(me, named).await.unwrap(), pending);

        db.accept_direct_chat(peer, space).await.unwrap();
        assert_eq!(db.chat_ref(pending).await.unwrap(), named);
        assert_eq!(db.chat_ref(space).await.unwrap(), named);
        assert_eq!(db.chat_id_of_ref(me, named).await.unwrap(), space);

        db.register_contact_direct_chat(marked, marked_space)
            .await
            .unwrap();
        let named = ChatRef::Direct(marked);
        assert_eq!(db.chat_ref(marked_space).await.unwrap(), named);
        assert_eq!(db.chat_id_of_ref(me, named).await.unwrap(), marked_space);

        assert_eq!(db.chat_ref(group).await.unwrap(), ChatRef::Group(group));
        assert_eq!(
            db.direct_chat_spaces().await.unwrap(),
            HashMap::from([(space.into(), peer), (marked_space.into(), marked)])
        );
    }

    /// A profile only lands when newer than the device's, and an agent's
    /// profile is the newest across its devices.
    #[tokio::test]
    async fn test_newest_profile_wins() {
        let db = projection().await;
        let agent_a = agent(1);
        let (d1, d2) = (device(10), device(11));
        db.save_agent_mapping(d1, agent_a).await.unwrap();
        db.save_agent_mapping(d2, agent_a).await.unwrap();

        assert!(db.save_profile(d1, profile("second"), 20).await.unwrap());
        assert!(!db.save_profile(d1, profile("first"), 10).await.unwrap());
        assert!(!db.save_profile(d1, profile("second"), 21).await.unwrap());
        assert_eq!(
            db.get_profile(agent_a).await.unwrap(),
            Some(profile("second"))
        );

        assert!(db.save_profile(d2, profile("third"), 30).await.unwrap());
        assert_eq!(
            db.get_profile(agent_a).await.unwrap(),
            Some(profile("third"))
        );

        assert!(
            db.save_profile(device(99), profile("stranger"), 40)
                .await
                .unwrap()
        );
        assert_eq!(db.get_profile(agent(2)).await.unwrap(), None);
    }

    /// Blocking an agent blocks every device that maps to it, and unblocking
    /// restores every device.
    #[tokio::test]
    async fn test_block_applies_to_all_devices_of_agent() {
        let db = projection().await;

        let agent_a = agent(1);
        let agent_b = agent(2);
        let (d1, d2, d3) = (device(10), device(11), device(20));

        // agent_a controls two devices, agent_b controls one.
        db.save_agent_mapping(d1, agent_a).await.unwrap();
        db.save_agent_mapping(d2, agent_a).await.unwrap();
        db.save_agent_mapping(d3, agent_b).await.unwrap();

        // Nothing blocked initially.
        assert!(!db.is_author_blocked(&d1).await.unwrap());
        assert!(!db.is_author_blocked(&d2).await.unwrap());
        assert!(!db.is_author_blocked(&d3).await.unwrap());

        db.block_agent(agent_a).await.unwrap();

        // Both of agent_a's devices are blocked; agent_b's device is not.
        assert!(db.is_author_blocked(&d1).await.unwrap());
        assert!(db.is_author_blocked(&d2).await.unwrap());
        assert!(!db.is_author_blocked(&d3).await.unwrap());

        db.unblock_agent(agent_a).await.unwrap();

        // Unblocking restores every device of the agent.
        assert!(!db.is_author_blocked(&d1).await.unwrap());
        assert!(!db.is_author_blocked(&d2).await.unwrap());
        assert!(!db.is_author_blocked(&d3).await.unwrap());
    }

    /// A device with no contact entry is never considered blocked.
    #[tokio::test]
    async fn test_unknown_device_is_not_blocked() {
        let db = projection().await;
        assert!(!db.is_author_blocked(&device(99)).await.unwrap());
    }

    /// A device newly mapped to an already-blocked agent is immediately blocked,
    /// since the block lives on the agent, not the device.
    #[tokio::test]
    async fn test_block_covers_devices_added_after_block() {
        let db = projection().await;
        let agent_a = agent(1);

        db.save_agent_mapping(device(10), agent_a).await.unwrap();
        db.block_agent(agent_a).await.unwrap();

        // A second device shows up for the same agent after the block.
        db.save_agent_mapping(device(11), agent_a).await.unwrap();

        assert!(db.is_author_blocked(&device(11)).await.unwrap());
    }

    /// `all_contact_agent_ids` returns one entry per agent, even when an agent
    /// has multiple devices, and includes blocked agents.
    #[tokio::test]
    async fn test_all_contact_agent_ids_dedups_by_agent() {
        let db = projection().await;

        let agent_a = agent(1);
        let agent_b = agent(2);

        db.save_agent_mapping(device(10), agent_a).await.unwrap();
        db.save_agent_mapping(device(11), agent_a).await.unwrap();
        db.save_agent_mapping(device(20), agent_b).await.unwrap();

        db.block_agent(agent_b).await.unwrap();

        assert_eq!(
            db.all_contact_agent_ids().await.unwrap(),
            maplit::btreeset![agent_a, agent_b]
        );
    }

    /// Chat log heads only ever move forward: a replayed (older) operation
    /// never overwrites a newer head.
    #[tokio::test]
    async fn test_chat_log_heads_monotonic() {
        let db = projection().await;
        let topic = *Topic::<kind::Untyped>::new([1; 32]);
        let author = device(10);

        let h3 = Hash::digest(b"op3");
        let h5 = Hash::digest(b"op5");

        let r3 = record_reference(&db, topic, h3, 3).await;
        let r5 = record_reference(&db, topic, h5, 5).await;

        db.record_chat_log_head(topic, author, 3, h3).await.unwrap();
        // Replay of an older op is ignored.
        db.record_chat_log_head(topic, author, 1, Hash::digest(b"op1"))
            .await
            .unwrap();
        let delta = db.ack_delta(topic, device(99)).await.unwrap();
        assert_eq!(
            delta.get(&author),
            Some(&AckedOp {
                reference: r3,
                seq: 3
            })
        );

        db.record_chat_log_head(topic, author, 5, h5).await.unwrap();
        let delta = db.ack_delta(topic, device(99)).await.unwrap();
        assert_eq!(
            delta.get(&author),
            Some(&AckedOp {
                reference: r5,
                seq: 5
            })
        );

        assert_eq!(db.ack_topic_ids().await.unwrap(), vec![topic]);
    }

    /// The per-topic lamport maximum only ever moves forward: a replayed
    /// (lower) counter never overwrites a higher one, topics are independent,
    /// and an unseen topic reads as 0.
    #[tokio::test]
    async fn test_chat_lamports_monotonic() {
        let db = projection().await;
        let topic_a = *Topic::<kind::Untyped>::new([1; 32]);
        let topic_b = *Topic::<kind::Untyped>::new([2; 32]);

        assert_eq!(db.max_chat_lamport(topic_a).await.unwrap(), 0);

        db.record_chat_lamport(topic_a, 3).await.unwrap();
        // Replay of an older message is ignored.
        db.record_chat_lamport(topic_a, 1).await.unwrap();
        assert_eq!(db.max_chat_lamport(topic_a).await.unwrap(), 3);

        db.record_chat_lamport(topic_a, 5).await.unwrap();
        assert_eq!(db.max_chat_lamport(topic_a).await.unwrap(), 5);

        db.record_chat_lamport(topic_b, 2).await.unwrap();
        assert_eq!(db.max_chat_lamport(topic_b).await.unwrap(), 2);
        assert_eq!(db.max_chat_lamport(topic_a).await.unwrap(), 5);
    }

    /// `record_message_ack` folds monotonically per (acker, author);
    /// `recorded_message_ack` reads the fold.
    #[tokio::test]
    async fn test_record_message_ack_change_detection() {
        let db = projection().await;
        let topic = *Topic::<kind::Untyped>::new([1; 32]);
        let (acker, author) = (device(10), device(20));
        let recorded = || db.recorded_message_ack(topic, acker, author);
        let ack = |label: &[u8], seq: SeqNum| AckedOp {
            reference: hash_reference(Hash::digest(label)),
            seq,
        };

        assert_eq!(recorded().await.unwrap(), None);
        db.record_message_ack(topic, acker, author, &ack(b"a", 2))
            .await
            .unwrap();
        assert_eq!(recorded().await.unwrap(), Some(2));
        // Replay of the same ack: the fold stays.
        db.record_message_ack(topic, acker, author, &ack(b"a", 2))
            .await
            .unwrap();
        assert_eq!(recorded().await.unwrap(), Some(2));
        // An older ack never regresses the fold.
        db.record_message_ack(topic, acker, author, &ack(b"old", 1))
            .await
            .unwrap();
        assert_eq!(recorded().await.unwrap(), Some(2));
        // A newer one advances it.
        db.record_message_ack(topic, acker, author, &ack(b"new", 7))
            .await
            .unwrap();
        assert_eq!(recorded().await.unwrap(), Some(7));
    }

    /// `ack_delta` is the per-author gap between the latest processed non-ack
    /// op and what `me` has already acked; `delivered_acks` folds every other
    /// acker, skipping devices of the author's own agent.
    #[tokio::test]
    async fn test_ack_delta_and_delivered_acks() {
        let db = projection().await;
        let topic = *Topic::<kind::Untyped>::new([1; 32]);

        let me = device(1);
        // Author with two devices under one agent, plus an unrelated author.
        let agent_a = agent(2);
        let (author_a, sibling_a) = (device(20), device(21));
        let author_b = device(30);
        db.save_agent_mapping(author_a, agent_a).await.unwrap();
        db.save_agent_mapping(sibling_a, agent_a).await.unwrap();
        db.save_agent_mapping(author_b, agent(3)).await.unwrap();

        let (hash_a, hash_b) = (Hash::digest(b"a4"), Hash::digest(b"b2"));
        let head_a = AckedOp {
            reference: record_reference(&db, topic, hash_a, 4).await,
            seq: 4,
        };
        let head_b = AckedOp {
            reference: record_reference(&db, topic, hash_b, 2).await,
            seq: 2,
        };
        db.record_chat_log_head(topic, author_a, head_a.seq, hash_a)
            .await
            .unwrap();
        db.record_chat_log_head(topic, author_b, head_b.seq, hash_b)
            .await
            .unwrap();
        // My own head must never appear in my delta.
        db.record_chat_log_head(topic, me, 9, Hash::digest(b"mine"))
            .await
            .unwrap();

        let delta = db.ack_delta(topic, me).await.unwrap();
        assert_eq!(
            delta,
            maplit::btreemap![author_a => head_a.clone(), author_b => head_b.clone()]
        );

        // Once I've acked author_a, only author_b remains in the delta.
        db.record_message_ack(topic, me, author_a, &head_a)
            .await
            .unwrap();
        let delta = db.ack_delta(topic, me).await.unwrap();
        assert_eq!(delta, maplit::btreemap![author_b => head_b.clone()]);

        // Delivered: my ack of author_a counts (different agent)...
        let delivered = db.delivered_acks(topic).await.unwrap();
        assert_eq!(delivered, maplit::btreemap![author_a => head_a.clone()]);

        // ...but an ack from the author's own sibling device does not.
        let newer_a = AckedOp {
            reference: hash_reference(Hash::digest(b"a6")),
            seq: 6,
        };
        db.record_message_ack(topic, sibling_a, author_a, &newer_a)
            .await
            .unwrap();
        let delivered = db.delivered_acks(topic).await.unwrap();
        assert_eq!(delivered, maplit::btreemap![author_a => head_a.clone()]);

        // An acker with no agent mapping counts as another agent, and the
        // fold takes the max seq per author across ackers.
        let newest_a = AckedOp {
            reference: hash_reference(Hash::digest(b"a8")),
            seq: 8,
        };
        db.record_message_ack(topic, device(99), author_a, &newest_a)
            .await
            .unwrap();
        db.record_message_ack(topic, device(99), author_b, &head_b)
            .await
            .unwrap();
        let delivered = db.delivered_acks(topic).await.unwrap();
        assert_eq!(
            delivered,
            maplit::btreemap![author_a => newest_a.clone(), author_b => head_b.clone()]
        );
    }

    fn reference(n: u8) -> OpReference {
        OpReference {
            hash_fn: HashFnId::ContentV1,
            digest: vec![n; 32],
        }
    }

    /// Copies of one operation resolve lowest sequence number first, the hash
    /// ordering those that share one, and only within their topic.
    #[tokio::test]
    async fn test_op_reference_copies_resolve_in_a_fixed_order() {
        let db = projection().await;
        let topic = *Topic::<kind::Untyped>::new([1; 32]);
        let other_topic = *Topic::<kind::Untyped>::new([2; 32]);
        let (low, high) = (Hash::from_bytes([1; 32]), Hash::from_bytes([2; 32]));
        let first = Hash::from_bytes([9; 32]);
        let elsewhere = Hash::from_bytes([3; 32]);

        db.add_op_reference(topic, high, reference(7), 5, false)
            .await
            .unwrap();
        db.add_op_reference(topic, low, reference(7), 5, false)
            .await
            .unwrap();
        db.add_op_reference(topic, first, reference(7), 2, false)
            .await
            .unwrap();
        db.add_op_reference(topic, Hash::from_bytes([4; 32]), reference(8), 0, false)
            .await
            .unwrap();
        db.add_op_reference(other_topic, elsewhere, reference(7), 0, false)
            .await
            .unwrap();

        assert_eq!(
            db.resolve_op_reference(topic, &reference(7)).await.unwrap(),
            vec![first, low, high]
        );
        assert_eq!(
            db.resolve_op_reference(topic, &reference(6)).await.unwrap(),
            vec![]
        );
        let copies: Vec<Hash> = db
            .op_references(topic)
            .await
            .unwrap()
            .into_iter()
            .filter_map(|(hash, found)| (found == reference(7)).then_some(hash))
            .collect();
        assert_eq!(copies, vec![first, low, high]);

        assert_eq!(
            db.op_reference(topic, low, HashFnId::ContentV1)
                .await
                .unwrap(),
            Some(reference(7))
        );
        assert_eq!(
            db.op_reference(other_topic, low, HashFnId::ContentV1)
                .await
                .unwrap(),
            None
        );
    }

    /// A delete is validated against the first copy of each target and
    /// tombstones every copy; one unresolved target invalidates it.
    #[tokio::test]
    async fn test_delete_targets_resolve_to_first_copy_and_all_copies() {
        let db = projection().await;
        let topic = *Topic::<kind::Untyped>::new([1; 32]);
        let (original, republished) = (Hash::from_bytes([5; 32]), Hash::from_bytes([1; 32]));
        let edit = Hash::from_bytes([6; 32]);
        db.add_op_reference(topic, republished, reference(7), 4, false)
            .await
            .unwrap();
        db.add_op_reference(topic, original, reference(7), 1, false)
            .await
            .unwrap();
        db.add_op_reference(topic, edit, reference(8), 2, false)
            .await
            .unwrap();

        let (canonical, copies) = db
            .resolve_delete_targets(topic, &maplit::btreeset![reference(7), reference(8)])
            .await
            .unwrap();
        assert_eq!(canonical, maplit::btreeset![original, edit]);
        assert_eq!(copies, maplit::btreeset![original, republished, edit]);

        let unresolved = db
            .resolve_delete_targets(topic, &maplit::btreeset![reference(7), reference(9)])
            .await;
        assert!(matches!(unresolved, Err(ProjectionError::InvalidOp(_))));
    }

    /// A tombstone on one copy of an edit's target is on every copy of it.
    #[tokio::test]
    async fn test_tombstoned_copy_covers_every_copy() {
        let db = projection().await;
        let topic = *Topic::<kind::Untyped>::new([1; 32]);
        let (original, republished) = (Hash::from_bytes([5; 32]), Hash::from_bytes([1; 32]));
        db.add_op_reference(topic, original, reference(7), 1, false)
            .await
            .unwrap();
        db.add_op_reference(topic, republished, reference(7), 4, false)
            .await
            .unwrap();
        assert_eq!(
            db.tombstoned_copy(topic, &reference(7)).await.unwrap(),
            None
        );

        db.add_tombstone(topic, republished, TombstoneReason::DeletedForMe)
            .await
            .unwrap();
        assert_eq!(
            db.tombstoned_copy(topic, &reference(7)).await.unwrap(),
            Some((original, TombstoneReason::DeletedForMe))
        );
    }

    #[tokio::test]
    async fn tombstones_follow_the_reference() {
        let dir = tempfile::tempdir().unwrap();
        let pool = create_sqlite_pool(
            dir.path().join("test_tombstones.db"),
            &sqlite_gate::SqliteGate::default(),
        )
        .await
        .unwrap()
        .pool()
        .clone();
        let db = OpProjection::new(pool.clone()).await.unwrap();

        let topic_a = *Topic::<kind::Untyped>::new([1; 32]);
        let topic_b = *Topic::<kind::Untyped>::new([2; 32]);
        let hash1 = Hash::digest(b"op1");
        let hash2 = Hash::digest(b"op2");
        let unprocessed = Hash::digest(b"op3");
        record_reference(&db, topic_a, hash1, 0).await;
        record_reference(&db, topic_a, hash2, 1).await;

        assert!(!db.is_tombstoned(topic_a, hash1).await.unwrap());

        db.add_tombstone(topic_a, hash1, TombstoneReason::DeletedForEveryone)
            .await
            .unwrap();
        db.add_tombstone(topic_a, hash2, TombstoneReason::DeletedForMe)
            .await
            .unwrap();
        // Adding the same hash again is idempotent.
        db.add_tombstone(topic_a, hash1, TombstoneReason::DeletedForEveryone)
            .await
            .unwrap();

        assert_eq!(
            db.tombstone_reason(topic_a, hash1).await.unwrap(),
            Some(TombstoneReason::DeletedForEveryone)
        );
        assert_eq!(
            db.tombstone_reason(topic_a, hash2).await.unwrap(),
            Some(TombstoneReason::DeletedForMe)
        );
        assert!(!db.is_tombstoned(topic_a, unprocessed).await.unwrap());

        // A topic only lists the tombstoned operations that were processed
        // in it, and a copy processed later is tombstoned right away.
        assert!(db.tombstoned_hashes(topic_b).await.unwrap().is_empty());
        record_reference(&db, topic_b, hash1, 0).await;
        assert_eq!(
            db.tombstoned_hashes(topic_b).await.unwrap(),
            maplit::btreeset![hash1]
        );

        // A reference can be tombstoned before any operation it names is
        // processed.
        db.add_reference_tombstone(&hash_reference(unprocessed), TombstoneReason::DeletedForMe)
            .await
            .unwrap();
        record_reference(&db, topic_b, unprocessed, 1).await;
        assert_eq!(
            db.tombstone_reason(topic_b, unprocessed).await.unwrap(),
            Some(TombstoneReason::DeletedForMe)
        );

        // Delete-for-me always wins: it upgrades an existing delete-for-everyone,
        // and a later delete-for-everyone never downgrades it back.
        db.add_tombstone(topic_a, hash1, TombstoneReason::DeletedForMe)
            .await
            .unwrap();
        assert_eq!(
            db.tombstone_reason(topic_a, hash1).await.unwrap(),
            Some(TombstoneReason::DeletedForMe)
        );
        db.add_tombstone(topic_a, hash1, TombstoneReason::DeletedForEveryone)
            .await
            .unwrap();
        assert_eq!(
            db.tombstone_reason(topic_a, hash1).await.unwrap(),
            Some(TombstoneReason::DeletedForMe)
        );

        assert_eq!(
            db.tombstoned_hashes(topic_a).await.unwrap(),
            maplit::btreeset![hash1, hash2]
        );

        // Tombstones persist across reopening the database.
        drop(db);
        pool.close().await;

        let pool = create_sqlite_pool(
            dir.path().join("test_tombstones.db"),
            &sqlite_gate::SqliteGate::default(),
        )
        .await
        .unwrap()
        .pool()
        .clone();
        let db = OpProjection::new(pool).await.unwrap();
        assert!(db.is_tombstoned(topic_a, hash1).await.unwrap());
        assert_eq!(
            db.tombstoned_hashes(topic_a).await.unwrap(),
            maplit::btreeset![hash1, hash2]
        );
    }
}
