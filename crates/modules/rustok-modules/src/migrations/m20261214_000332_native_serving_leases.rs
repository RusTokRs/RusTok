//! Time-bounded native serving authority, independent of rollout phase.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let (uuid, timestamp) = match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => ("UUID", "TIMESTAMPTZ"),
            SupportedBackend::Sqlite => ("TEXT", "TEXT"),
        };
        manager.get_connection().execute_unprepared(&format!(
            "CREATE TABLE module_static_native_serving_leases (
                rollout_id {uuid} PRIMARY KEY REFERENCES module_static_native_ingress_observations(rollout_id) ON DELETE RESTRICT,
                lease_key {uuid} NOT NULL UNIQUE,
                operator_id {uuid} NOT NULL,
                trace_id TEXT NOT NULL CHECK (length(trim(trace_id)) BETWEEN 1 AND 512),
                correlation_id {uuid} NOT NULL,
                executor_id {uuid} NOT NULL,
                request_digest TEXT NOT NULL CHECK (length(request_digest) = 71),
                evidence_digest TEXT NOT NULL CHECK (length(evidence_digest) = 71),
                launch_plan_digest TEXT NOT NULL CHECK (length(launch_plan_digest) = 71),
                bridge_json TEXT NOT NULL,
                generation BIGINT NOT NULL CHECK (generation >= 1),
                last_observation_digest TEXT NOT NULL CHECK (length(last_observation_digest) = 71),
                observed_at {timestamp} NOT NULL,
                issued_at {timestamp} NOT NULL CHECK (issued_at >= observed_at),
                expires_at {timestamp} NOT NULL CHECK (expires_at > issued_at),
                authorized_until {timestamp} NOT NULL CHECK (authorized_until >= expires_at)
            )"
        )).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "native serving leases cannot be discarded implicitly".into(),
        ))
    }
}
