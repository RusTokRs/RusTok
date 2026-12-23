//! Durable identity and bounded result for an authorized queue-drain batch.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        let (uuid_type, time_type, integer, digest_guard) = match backend {
            SupportedBackend::Postgres => (
                "UUID",
                "TIMESTAMPTZ",
                "BIGINT",
                "request_digest ~ '^sha256:[0-9a-f]{64}$'",
            ),
            SupportedBackend::Sqlite => (
                "TEXT",
                "TEXT",
                "INTEGER",
                "length(request_digest)=71 AND substr(request_digest,1,7)='sha256:' AND substr(request_digest,8) NOT GLOB '*[^0-9a-f]*'",
            ),
        };
        let db = manager.get_connection();
        db.execute_unprepared(&format!(
            "CREATE TABLE module_artifact_queue_drain_receipts (
                tenant_id {uuid_type} NOT NULL,
                idempotency_key {uuid_type} NOT NULL,
                installation_id {uuid_type} NOT NULL,
                actor_id {uuid_type} NOT NULL,
                correlation_id {uuid_type} NOT NULL,
                trace_id TEXT NOT NULL CHECK (length(trim(trace_id)) BETWEEN 1 AND 512),
                reason TEXT NOT NULL CHECK (length(trim(reason)) BETWEEN 1 AND 2000),
                request_digest TEXT NOT NULL CHECK ({digest_guard}),
                batch_limit INTEGER NOT NULL CHECK (batch_limit BETWEEN 1 AND 500),
                drained_events {integer},
                drained_schedules {integer},
                remaining_pending {integer},
                created_at {time_type} NOT NULL,
                completed_at {time_type},
                PRIMARY KEY (tenant_id, idempotency_key),
                CHECK (
                    (completed_at IS NULL AND drained_events IS NULL AND drained_schedules IS NULL AND remaining_pending IS NULL)
                    OR (completed_at IS NOT NULL AND drained_events IS NOT NULL AND drained_schedules IS NOT NULL AND remaining_pending IS NOT NULL
                        AND drained_events BETWEEN 0 AND batch_limit AND drained_schedules BETWEEN 0 AND batch_limit AND remaining_pending >= 0)
                )
            )"
        )).await?;
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared(
                "ALTER TABLE module_artifact_queue_drain_receipts ENABLE ROW LEVEL SECURITY;
                 CREATE POLICY module_artifact_queue_drain_receipts_scope ON module_artifact_queue_drain_receipts
                 USING (tenant_id::text = current_setting('rustok.tenant_id',true))
                 WITH CHECK (tenant_id::text = current_setting('rustok.tenant_id',true))",
            ).await?;
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "queue-drain receipts cannot be discarded safely".into(),
        ))
    }
}
