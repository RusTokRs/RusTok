//! Durable link between an observed activation and its exact live bridge.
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
            "CREATE TABLE module_static_native_serving_activations (
                rollout_id {uuid} PRIMARY KEY REFERENCES module_static_native_serving_leases(rollout_id) ON DELETE RESTRICT,
                lease_key {uuid} NOT NULL UNIQUE REFERENCES module_static_native_serving_leases(lease_key) ON DELETE RESTRICT,
                intent_key {uuid} NOT NULL UNIQUE,
                request_digest TEXT NOT NULL CHECK (length(request_digest) = 71),
                continuity_digest TEXT NOT NULL CHECK (length(continuity_digest) = 71),
                activation_generation BIGINT NOT NULL CHECK (activation_generation >= 2),
                rollout_state_revision BIGINT NOT NULL CHECK (rollout_state_revision >= 1),
                observation_revision BIGINT NOT NULL CHECK (observation_revision >= 1),
                release_state_revision BIGINT NOT NULL CHECK (release_state_revision >= 1),
                activated_at {timestamp} NOT NULL
            )"
        )).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "native serving activation history cannot be discarded implicitly".into(),
        ))
    }
}
