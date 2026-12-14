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
            "CREATE TABLE module_static_native_ingress_observations (
                rollout_id {uuid} PRIMARY KEY,
                dispatch_key {uuid} NOT NULL UNIQUE,
                actor_id {uuid} NOT NULL,
                evidence_digest TEXT NOT NULL CHECK (length(evidence_digest) = 71),
                observation_json TEXT NOT NULL,
                observed_at {timestamp} NOT NULL,
                recorded_at {timestamp} NOT NULL CHECK (recorded_at >= observed_at),
                FOREIGN KEY (rollout_id, dispatch_key)
                    REFERENCES module_static_native_ingress_authorizations(rollout_id, dispatch_key) ON DELETE RESTRICT
            )"
        )).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "native ingress observations cannot be discarded implicitly".into(),
        ))
    }
}
