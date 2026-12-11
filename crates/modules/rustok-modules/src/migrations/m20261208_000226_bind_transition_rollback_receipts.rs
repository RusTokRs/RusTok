use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

/// Preserve the requested activation identity for transition-scoped rollback.
/// Legacy receipts have no trustworthy requested identity and stay NULL.
/// Never infer it from mutable serving state.
#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => {
                "ALTER TABLE module_artifact_rollback_operations ADD COLUMN requested_activation_operation_id UUID REFERENCES module_artifact_activation_operations(operation_id)"
            }
            SupportedBackend::Sqlite => {
                "ALTER TABLE module_artifact_rollback_operations ADD COLUMN requested_activation_operation_id TEXT REFERENCES module_artifact_activation_operations(operation_id)"
            }
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "transition rollback receipt identity cannot be discarded safely".into(),
        ))
    }
}
