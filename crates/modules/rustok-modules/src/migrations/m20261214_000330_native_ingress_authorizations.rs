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
            "CREATE TABLE module_static_native_ingress_authorizations (
                rollout_id {uuid} PRIMARY KEY REFERENCES module_static_native_traffic_authorizations(rollout_id) ON DELETE RESTRICT,
                publication_key {uuid} NOT NULL UNIQUE,
                actor_id {uuid} NOT NULL,
                trace_id TEXT NOT NULL CHECK (length(trim(trace_id)) BETWEEN 1 AND 512),
                correlation_id {uuid} NOT NULL,
                request_digest TEXT NOT NULL CHECK (length(request_digest) = 71),
                plan_digest TEXT NOT NULL CHECK (length(plan_digest) = 71),
                ingress_port INTEGER NOT NULL CHECK (ingress_port BETWEEN 1 AND 65535),
                traffic_command_json TEXT NOT NULL,
                evidence_digest TEXT NOT NULL CHECK (length(evidence_digest) = 71),
                authorized_at {timestamp} NOT NULL,
                expires_at {timestamp} NOT NULL CHECK (expires_at > authorized_at),
                dispatch_key {uuid} NULL UNIQUE,
                dispatched_at {timestamp} NULL,
                UNIQUE (rollout_id, dispatch_key),
                CHECK ((dispatch_key IS NULL AND dispatched_at IS NULL) OR
                    (dispatch_key IS NOT NULL AND dispatched_at IS NOT NULL
                        AND authorized_at <= dispatched_at AND dispatched_at < expires_at))
            )"
        )).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "native ingress authorizations cannot be discarded implicitly".into(),
        ))
    }
}
