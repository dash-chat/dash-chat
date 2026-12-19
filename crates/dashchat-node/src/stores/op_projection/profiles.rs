use crate::TopicOperation;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;

use aliased::Aliasing;

use super::{OpProjection, ProjectionError, operation_timestamp};
use crate::{AgentId, DeviceId, Profile, SystemNotification, TopicId};

pub(super) const TABLES: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS devices (
        device_id BLOB PRIMARY KEY,
        agent_id BLOB NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS agents (
        agent_id BLOB PRIMARY KEY,
        blocked BOOLEAN NOT NULL DEFAULT FALSE
    )",
    "CREATE TABLE IF NOT EXISTS device_profiles (
        device_id BLOB NOT NULL PRIMARY KEY,
        profile BLOB NOT NULL,
        timestamp INTEGER NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS chat_profiles (
        topic_id BLOB NOT NULL,
        device_id BLOB NOT NULL,
        PRIMARY KEY (topic_id, device_id)
    )",
];

impl OpProjection {
    pub async fn all_contact_agent_ids(&self) -> anyhow::Result<BTreeSet<AgentId>> {
        let rows: Vec<(AgentId,)> = sqlx::query_as("SELECT agent_id FROM agents")
            .fetch_all(&mut *self.conn().await?)
            .await?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }

    pub async fn lookup_contact_by_device_id(
        &self,
        device_id: DeviceId,
    ) -> anyhow::Result<Option<AgentId>> {
        let row: Option<(AgentId,)> =
            sqlx::query_as("SELECT agent_id FROM devices WHERE device_id = ?")
                .bind(device_id)
                .fetch_optional(&mut *self.conn().await?)
                .await?;
        Ok(row.map(|(id,)| id))
    }

    /// Look up the device ID for a given agent ID.
    ///
    /// This is temporary, and will not be needed once device gropus are
    /// implemented and [ChatMember] becomes [AgentId].
    pub async fn lookup_contact_by_agent_id(
        &self,
        agent_id: AgentId,
    ) -> anyhow::Result<Option<DeviceId>> {
        let row: Option<(DeviceId,)> =
            sqlx::query_as("SELECT device_id FROM devices WHERE agent_id = ?")
                .bind(agent_id)
                .fetch_optional(&mut *self.conn().await?)
                .await?;
        Ok(row.map(|(id,)| id))
    }

    /// Look up every device known to belong to a given agent.
    pub async fn lookup_devices_by_agent_id(
        &self,
        agent_id: AgentId,
    ) -> anyhow::Result<Vec<DeviceId>> {
        let rows: Vec<(DeviceId,)> =
            sqlx::query_as("SELECT device_id FROM devices WHERE agent_id = ?")
                .bind(agent_id)
                .fetch_all(&mut *self.conn().await?)
                .await?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }

    /// Look up multiple contacts in a single query.
    ///
    /// Returns a map from `DeviceId` to its `AgentId`. Devices that have no
    /// contact entry are simply absent from the map — the caller can compare
    /// against the input slice to find which lookups missed.
    pub async fn lookup_contacts(
        &self,
        device_ids: impl IntoIterator<Item = &DeviceId>,
    ) -> anyhow::Result<HashMap<DeviceId, AgentId>> {
        let device_ids = device_ids.into_iter().collect::<Vec<_>>();
        if device_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut q = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
            "SELECT device_id, agent_id FROM devices WHERE device_id IN (",
        );
        let mut ids = q.separated(", ");
        for id in device_ids {
            ids.push_bind(*id);
        }
        q.push(")");
        Ok(q.build_query_as::<(DeviceId, AgentId)>()
            .fetch_all(&mut *self.conn().await?)
            .await?
            .into_iter()
            .collect())
    }

    pub async fn is_author_blocked(&self, device_id: &DeviceId) -> anyhow::Result<bool> {
        let row: Option<(bool,)> = sqlx::query_as(
            "
            SELECT blocked FROM agents
            JOIN devices ON agents.agent_id = devices.agent_id
            WHERE devices.device_id = ?
            ",
        )
        .bind(device_id)
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        Ok(row.map(|(blocked,)| blocked).unwrap_or(false))
    }

    /// Whether `device` has written a profile in the chat `topic`.
    pub async fn has_profile_in(&self, topic: TopicId, device: DeviceId) -> anyhow::Result<bool> {
        let row: Option<(i64,)> =
            sqlx::query_as("SELECT 1 FROM chat_profiles WHERE topic_id = ? AND device_id = ?")
                .bind(topic.as_bytes().to_vec())
                .bind(device)
                .fetch_optional(&mut *self.conn().await?)
                .await?;
        Ok(row.is_some())
    }

    pub(super) async fn record_profile_in(
        &self,
        topic: TopicId,
        device: DeviceId,
    ) -> anyhow::Result<()> {
        sqlx::query("INSERT OR IGNORE INTO chat_profiles (topic_id, device_id) VALUES (?, ?)")
            .bind(topic.as_bytes().to_vec())
            .bind(device)
            .execute(&mut *self.conn().await?)
            .await?;
        Ok(())
    }

    pub async fn is_agent_blocked(&self, agent_id: AgentId) -> anyhow::Result<bool> {
        let row: Option<(bool,)> = sqlx::query_as("SELECT blocked FROM agents WHERE agent_id = ?")
            .bind(agent_id)
            .fetch_optional(&mut *self.conn().await?)
            .await?;
        Ok(row.map(|(blocked,)| blocked).unwrap_or(false))
    }

    /// The newest profile published by any device known to belong to the agent.
    pub async fn get_profile(&self, agent_id: AgentId) -> anyhow::Result<Option<Profile>> {
        let row: Option<(Profile,)> = sqlx::query_as(
            "
            SELECT profile FROM device_profiles
            JOIN devices ON device_profiles.device_id = devices.device_id
            WHERE devices.agent_id = ?
            ORDER BY timestamp DESC
            LIMIT 1
            ",
        )
        .bind(agent_id)
        .fetch_optional(&mut *self.conn().await?)
        .await?;
        Ok(row.map(|(profile,)| profile))
    }

    pub(super) async fn introduce_agent(
        &self,
        device_id: DeviceId,
        agent_id: AgentId,
        profile: &Profile,
        operation: &TopicOperation,
    ) -> anyhow::Result<SystemNotification> {
        self.save_agent_mapping(device_id, agent_id).await?;
        self.save_profile(device_id, profile.clone(), operation_timestamp(operation))
            .await?;
        Ok(SystemNotification::AgentsIntroduced {
            agents: BTreeMap::from([(device_id, agent_id)]),
        })
    }

    /// Record the agent of each of `devices`, which is the device itself, so
    /// that what they write can be attributed to someone.
    pub(crate) async fn introduce_devices(
        &self,
        devices: impl IntoIterator<Item = DeviceId>,
    ) -> anyhow::Result<SystemNotification> {
        let mut agents = BTreeMap::new();
        for device in devices {
            let agent = AgentId::from(device);
            self.save_agent_mapping(device, agent).await?;
            agents.insert(device, agent);
        }
        Ok(SystemNotification::AgentsIntroduced { agents })
    }

    /// An agent goes by its one device's key, so a contact request or
    /// acceptance that names another agent is not its author's.
    pub(super) fn enforce_own_agent(
        author: DeviceId,
        agent_id: AgentId,
    ) -> Result<(), ProjectionError> {
        if agent_id == AgentId::from(author) {
            Ok(())
        } else {
            Err(ProjectionError::invalid(format!(
                "{:?} names an agent that is not its own",
                author.aliased()
            )))
        }
    }

    pub(super) async fn save_agent_mapping(
        &self,
        device_id: DeviceId,
        agent_id: AgentId,
    ) -> anyhow::Result<()> {
        sqlx::query("INSERT OR IGNORE INTO devices (device_id, agent_id) VALUES (?, ?)")
            .bind(device_id)
            .bind(agent_id)
            .execute(&mut *self.conn().await?)
            .await?;

        sqlx::query("INSERT OR IGNORE INTO agents (agent_id) VALUES (?)")
            .bind(agent_id)
            .execute(&mut *self.conn().await?)
            .await?;
        Ok(())
    }

    pub(super) async fn ensure_agent(&self, agent_id: AgentId) -> anyhow::Result<()> {
        sqlx::query("INSERT OR IGNORE INTO agents (agent_id) VALUES (?)")
            .bind(agent_id)
            .execute(&mut *self.conn().await?)
            .await?;
        Ok(())
    }

    /// Keep the newest profile per device. The same profile reaches us once
    /// per chat it was published to, and an older one may arrive after a newer
    /// one, so a write only lands when `timestamp` is newer than the row's.
    /// Returns whether the held profile differs from before.
    pub(super) async fn save_profile(
        &self,
        device_id: DeviceId,
        profile: Profile,
        timestamp: u64,
    ) -> anyhow::Result<bool> {
        let current: Option<(Profile, i64)> =
            sqlx::query_as("SELECT profile, timestamp FROM device_profiles WHERE device_id = ?")
                .bind(device_id)
                .fetch_optional(&mut *self.conn().await?)
                .await?;
        let timestamp = i64::try_from(timestamp)?;
        if let Some((_, held)) = current
            && held >= timestamp
        {
            return Ok(false);
        }
        let changed = current.is_none_or(|(held, _)| held != profile);
        sqlx::query(
            "
            INSERT INTO device_profiles (device_id, profile, timestamp) VALUES (?, ?, ?)
            ON CONFLICT(device_id) DO UPDATE SET
                profile = excluded.profile,
                timestamp = excluded.timestamp
            ",
        )
        .bind(device_id)
        .bind(profile)
        .bind(timestamp)
        .execute(&mut *self.conn().await?)
        .await?;
        Ok(changed)
    }

    pub(super) async fn block_agent(&self, agent_id: AgentId) -> anyhow::Result<()> {
        sqlx::query("UPDATE agents SET blocked = TRUE WHERE agent_id = ?")
            .bind(agent_id)
            .execute(&mut *self.conn().await?)
            .await?;
        Ok(())
    }

    pub(super) async fn unblock_agent(&self, agent_id: AgentId) -> anyhow::Result<()> {
        sqlx::query("UPDATE agents SET blocked = FALSE WHERE agent_id = ?")
            .bind(agent_id)
            .execute(&mut *self.conn().await?)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::device;
    use super::*;

    #[test]
    fn a_device_speaks_only_for_its_own_agent() {
        let author = device(1);
        assert!(OpProjection::enforce_own_agent(author, AgentId::from(author)).is_ok());
        assert!(matches!(
            OpProjection::enforce_own_agent(author, AgentId::from(device(2))),
            Err(ProjectionError::InvalidOp(_))
        ));
    }
}
