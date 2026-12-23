use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

/// Exact running sibling lookup for serialized schedule claim admission.
#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        SupportedBackend::new(manager.get_database_backend())?;
        manager.get_connection().execute_unprepared(
            "CREATE INDEX module_artifact_schedule_running_binding_idx ON module_artifact_schedule_deliveries (tenant_id, installation_id, binding_id, schedule_digest) WHERE status = 'running'"
        ).await?;
        Ok(())
    }
    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("DROP INDEX module_artifact_schedule_running_binding_idx")
            .await?;
        Ok(())
    }
}
