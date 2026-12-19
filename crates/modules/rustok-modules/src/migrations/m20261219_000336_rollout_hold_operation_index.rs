use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Use the stable serde tag and operation UUID string. On SQLite an
        // unrelated malformed hold must not prevent index build or scoped work.
        let operation = match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => {
                "CASE WHEN kind ->> 'kind' = 'ActiveRolloutWindow' \
                 THEN kind #>> '{details,operation_id}' END"
            }
            SupportedBackend::Sqlite => {
                "CASE WHEN json_valid(kind) THEN CASE WHEN json_extract(kind, '$.kind') = 'ActiveRolloutWindow' \
                 THEN json_extract(kind, '$.details.operation_id') END END"
            }
        };
        manager
            .get_connection()
            .execute_unprepared(&format!(
                "CREATE INDEX idx_module_retention_holds_rollout_operation \
                 ON module_retention_holds (({operation})) WHERE ({operation}) IS NOT NULL"
            ))
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        SupportedBackend::new(manager.get_database_backend())?;
        manager
            .get_connection()
            .execute_unprepared("DROP INDEX idx_module_retention_holds_rollout_operation")
            .await?;
        Ok(())
    }
}
