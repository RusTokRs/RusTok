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
                "ALTER TABLE media_upload_sessions ADD COLUMN owner_module VARCHAR(64);
             UPDATE media_upload_sessions
             SET owner_module = (
                 SELECT a.owner_module FROM media_assets a
                 WHERE a.upload_session_id = media_upload_sessions.id
                   AND a.tenant_id = media_upload_sessions.tenant_id
             )
             WHERE staging_key LIKE 'media/staging/tenants/%/modules/%';",
            )
            .await?;
        transaction.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("ALTER TABLE media_upload_sessions DROP COLUMN owner_module;")
            .await?;
        Ok(())
    }
}
