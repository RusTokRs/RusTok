//! One immutable drain receipt per native replacement assignment.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let (uuid, timestamp) = match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => ("UUID", "TIMESTAMPTZ"),
            SupportedBackend::Sqlite => ("TEXT", "TEXT"),
        };
        manager.get_connection().execute_unprepared(&format!(
            "CREATE TABLE module_static_native_predecessor_drains (
                rollout_id {uuid} NOT NULL,
                predecessor_rollout_id {uuid} NOT NULL,
                node_id TEXT NOT NULL CHECK (length(trim(node_id)) BETWEEN 1 AND 128),
                role TEXT NOT NULL CHECK (role = 'monolith'),
                predecessor_pid BIGINT NOT NULL CHECK (predecessor_pid BETWEEN 1 AND 4294967295),
                candidate_observation_revision BIGINT NOT NULL CHECK (candidate_observation_revision > 0),
                predecessor_observation_revision BIGINT NOT NULL CHECK (predecessor_observation_revision > 0),
                candidate_artifact_digest TEXT NOT NULL CHECK (length(candidate_artifact_digest) = 71),
                predecessor_artifact_digest TEXT NOT NULL CHECK (length(predecessor_artifact_digest) = 71),
                actor_id {uuid} NOT NULL,
                idempotency_key {uuid} NOT NULL UNIQUE,
                request_digest TEXT NOT NULL CHECK (length(request_digest) = 71),
                recorded_at {timestamp} NOT NULL DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (rollout_id, node_id, role),
                CHECK (rollout_id <> predecessor_rollout_id),
                FOREIGN KEY (rollout_id, node_id, role)
                    REFERENCES module_static_distribution_rollout_assignments(rollout_id, node_id, role) ON DELETE RESTRICT,
                FOREIGN KEY (predecessor_rollout_id, node_id, role)
                    REFERENCES module_static_distribution_rollout_assignments(rollout_id, node_id, role) ON DELETE RESTRICT
            )"
        )).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "native predecessor drain evidence cannot be discarded implicitly".into(),
        ))
    }
}
