use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

/// Bounded namespace-local lookup of unresolved permanent allocations.
#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "CREATE INDEX idx_artifact_data_unsettled_key_scope
               ON module_artifact_data_physical_keys (tenant_id, data_owner_id, namespace_instance_id)
               WHERE state = 'reserved' AND abandoned_at IS NULL"
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("DROP INDEX idx_artifact_data_unsettled_key_scope")
            .await?;
        Ok(())
    }
}
