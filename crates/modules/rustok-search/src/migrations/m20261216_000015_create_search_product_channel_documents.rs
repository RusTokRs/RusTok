use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        apply(manager, UP).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        apply(manager, DOWN).await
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
            "Product channel Search storage does not support {backend:?}"
        ))),
    }
}

const UP: &str = r#"
CREATE TABLE search_product_channel_scopes (
    tenant_id UUID NOT NULL,
    channel_id UUID NOT NULL,
    locale VARCHAR(32) NOT NULL CHECK (locale <> ''),
    generation BIGINT NOT NULL CHECK (generation > 0),
    PRIMARY KEY (tenant_id, channel_id, locale)
);

CREATE TABLE search_product_channel_documents (
    tenant_id UUID NOT NULL,
    channel_id UUID NOT NULL,
    locale VARCHAR(32) NOT NULL,
    product_id UUID NOT NULL,
    channel_slug TEXT NOT NULL CHECK (channel_slug <> ''),
    document JSONB NOT NULL CHECK (jsonb_typeof(document) = 'object'),
    PRIMARY KEY (tenant_id, channel_id, locale, product_id),
    FOREIGN KEY (tenant_id, channel_id, locale)
        REFERENCES search_product_channel_scopes (tenant_id, channel_id, locale) ON DELETE CASCADE
);
"#;

const DOWN: &str = r#"
DROP TABLE search_product_channel_documents;
DROP TABLE search_product_channel_scopes;
"#;
