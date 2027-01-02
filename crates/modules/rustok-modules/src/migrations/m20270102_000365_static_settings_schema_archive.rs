use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        crate::backend::SupportedBackend::new(manager.get_database_backend())?;
        // TEXT retains JSON number spelling and precision on both backends.
        // Receipt operation labels reference the immutable digest. Keep the
        // evidence for at least as long as any receipt can be retried.
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE module_static_settings_schema_archive (\
                 module_slug TEXT NOT NULL, schema_digest TEXT NOT NULL, \
                 schema_document TEXT NOT NULL, PRIMARY KEY (module_slug, schema_digest))",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "static settings schema evidence must be retained for receipt replay".into(),
        ))
    }
}
