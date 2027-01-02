use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        crate::backend::SupportedBackend::new(manager.get_database_backend())?;
        // Existing values have no verified schema identity. Only a validated
        // owner write can associate a document with an archived schema.
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE tenant_modules ADD COLUMN settings_schema_digest TEXT \
             CHECK (settings_schema_digest IS NULL OR length(settings_schema_digest) = 64)",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "persisted static settings schema identity cannot be discarded".into(),
        ))
    }
}
