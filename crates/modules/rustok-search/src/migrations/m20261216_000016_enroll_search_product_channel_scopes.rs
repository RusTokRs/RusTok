use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        apply(manager, "ALTER TABLE search_product_channel_scopes ADD COLUMN managed_slug VARCHAR(100) CHECK (managed_slug <> '')").await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        apply(
            manager,
            "ALTER TABLE search_product_channel_scopes DROP COLUMN managed_slug",
        )
        .await
    }
}

async fn apply(manager: &SchemaManager<'_>, sql: &str) -> Result<(), DbErr> {
    match manager.get_database_backend() {
        DatabaseBackend::Postgres => manager
            .get_connection()
            .execute_unprepared(sql)
            .await
            .map(|_| ()),
        DatabaseBackend::Sqlite => Ok(()),
        backend => Err(DbErr::Custom(format!(
            "Product channel Search does not support {backend:?}"
        ))),
    }
}
