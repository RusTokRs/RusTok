use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        apply(
            manager,
            "CREATE TABLE search_product_enrollment_fences (
                tenant_id UUID PRIMARY KEY,
                generation BIGINT NOT NULL CHECK (generation > 0)
            )",
        )
        .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        apply(manager, "DROP TABLE search_product_enrollment_fences").await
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
            "Product Search enrollment does not support {backend:?}"
        ))),
    }
}
