//! Tenant-scoped, advisory continuation for bounded snapshot maintenance.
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
        let db = manager.get_connection();
        let id_type = match backend {
            SupportedBackend::Postgres => "UUID",
            SupportedBackend::Sqlite => "TEXT",
        };
        db.execute_unprepared(&format!(
            "CREATE TABLE module_artifact_data_snapshot_scan_cursors (
                tenant_id {id_type} NOT NULL,
                scan_kind TEXT NOT NULL CHECK (scan_kind IN ('collection','copy_intent')),
                revision BIGINT NOT NULL CHECK (revision > 0),
                after_rank INTEGER NULL CHECK (after_rank BETWEEN 0 AND 2),
                after_id {id_type} NULL,
                PRIMARY KEY (tenant_id, scan_kind),
                CHECK ((after_rank IS NULL) = (after_id IS NULL)),
                CHECK (scan_kind <> 'copy_intent' OR after_rank IS NULL OR after_rank = 0)
            )"
        ))
        .await?;
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared(
                "ALTER TABLE module_artifact_data_snapshot_scan_cursors ENABLE ROW LEVEL SECURITY",
            )
            .await?;
            db.execute_unprepared(
                "CREATE POLICY module_artifact_data_snapshot_scan_cursors_scope
                 ON module_artifact_data_snapshot_scan_cursors
                 USING (tenant_id::text = current_setting('rustok.tenant_id', true))
                 WITH CHECK (tenant_id::text = current_setting('rustok.tenant_id', true))",
            )
            .await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Losing a scheduling checkpoint causes another bounded scan, not
        // loss of a claim, retention decision, or physical object identity.
        manager
            .get_connection()
            .execute_unprepared("DROP TABLE module_artifact_data_snapshot_scan_cursors")
            .await
            .map(|_| ())
    }
}
