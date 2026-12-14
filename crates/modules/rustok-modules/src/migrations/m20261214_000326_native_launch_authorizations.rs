//! Successor launch decisions are independent of predecessor stop decisions.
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
        manager
            .get_connection()
            .execute_unprepared(&format!(
                "CREATE TABLE module_static_native_launch_authorizations (
                    rollout_id {uuid} PRIMARY KEY,
                    node_id TEXT NOT NULL CHECK (length(trim(node_id)) BETWEEN 1 AND 128),
                    role TEXT NOT NULL CHECK (role = 'monolith'),
                    launch_plan_digest TEXT NOT NULL CHECK (length(launch_plan_digest) = 71),
                    signed_evidence_digest TEXT NOT NULL CHECK (length(signed_evidence_digest) = 71),
                    request_digest TEXT NOT NULL CHECK (length(request_digest) = 71),
                    idempotency_key {uuid} NOT NULL UNIQUE,
                    actor_id {uuid} NOT NULL,
                    trace_id TEXT NOT NULL CHECK (length(trim(trace_id)) BETWEEN 1 AND 512),
                    correlation_id {uuid} NOT NULL,
                    expires_at {timestamp} NOT NULL,
                    authorized_at {timestamp} NOT NULL DEFAULT CURRENT_TIMESTAMP,
                    dispatch_key {uuid} NULL UNIQUE,
                    dispatch_actor_id {uuid} NULL,
                    dispatch_expires_at {timestamp} NULL,
                    CHECK ((dispatch_key IS NULL AND dispatch_actor_id IS NULL AND dispatch_expires_at IS NULL)
                        OR (dispatch_key IS NOT NULL AND dispatch_actor_id IS NOT NULL
                            AND dispatch_expires_at IS NOT NULL AND dispatch_expires_at <= expires_at)),
                    FOREIGN KEY (rollout_id, node_id, role)
                        REFERENCES module_static_native_predecessor_drains(rollout_id, node_id, role)
                        ON DELETE RESTRICT
                )"
            ))
            .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "native launch authorizations cannot be discarded implicitly".into(),
        ))
    }
}
