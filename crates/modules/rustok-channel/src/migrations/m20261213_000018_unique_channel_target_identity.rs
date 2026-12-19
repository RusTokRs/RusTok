use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::ConnectionTrait;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Existing duplicates must be resolved explicitly by the operator.
        // The index build is atomic; never discard targets or settings.
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE UNIQUE INDEX uq_channel_targets_channel_identity
             ON channel_targets (channel_id, target_type, value)
             WHERE target_type <> 'web_domain'",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("DROP INDEX uq_channel_targets_channel_identity")
            .await?;
        Ok(())
    }
}
