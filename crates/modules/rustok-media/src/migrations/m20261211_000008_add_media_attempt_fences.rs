use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let transaction = manager.get_connection().begin().await?;
        transaction
            .execute_unprepared(
                "ALTER TABLE media_upload_sessions ADD COLUMN attempt_id UUID;
             ALTER TABLE media_renditions ADD COLUMN attempt_id UUID;",
            )
            .await?;
        transaction.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let transaction = manager.get_connection().begin().await?;
        transaction
            .execute_unprepared(
                "ALTER TABLE media_renditions DROP COLUMN attempt_id;
             ALTER TABLE media_upload_sessions DROP COLUMN attempt_id;",
            )
            .await?;
        transaction.commit().await
    }
}
