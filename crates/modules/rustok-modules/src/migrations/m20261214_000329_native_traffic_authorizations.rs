//! Traffic authorization does not share authority with worker startup.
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
            "CREATE TABLE module_static_native_traffic_authorizations (
                rollout_id {uuid} PRIMARY KEY REFERENCES module_static_native_worker_admissions(rollout_id) ON DELETE RESTRICT,
                plan_digest TEXT NOT NULL CHECK (length(plan_digest) = 71),
                request_digest TEXT NOT NULL CHECK (length(request_digest) = 71),
                idempotency_key {uuid} NOT NULL UNIQUE,
                actor_id {uuid} NOT NULL,
                trace_id TEXT NOT NULL CHECK (length(trim(trace_id)) BETWEEN 1 AND 512),
                correlation_id {uuid} NOT NULL,
                observation_json TEXT NOT NULL,
                attestation_digest TEXT NOT NULL CHECK (length(attestation_digest) = 71),
                observed_at {timestamp} NOT NULL,
                authorized_at {timestamp} NOT NULL CHECK (observed_at <= authorized_at),
                expires_at {timestamp} NOT NULL CHECK (authorized_at < expires_at),
                consumed_at {timestamp} NULL CHECK (
                    consumed_at IS NULL OR (authorized_at <= consumed_at AND consumed_at < expires_at)
                )
            )"
        )).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "native traffic authorizations cannot be discarded implicitly".into(),
        ))
    }
}
