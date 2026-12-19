use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

// Owner-local recovery evidence, intentionally independent of category
// cascade deletion. A pending hold can survive an ambiguous local outcome.
const UP: &str = r#"
CREATE TABLE taxonomy_category_media_retain_attempts (
    assignment_id UUID NOT NULL PRIMARY KEY,
    tenant_id UUID NOT NULL,
    term_id UUID NOT NULL,
    presentation_revision BIGINT NOT NULL CHECK (presentation_revision >= 0),
    slot INTEGER NOT NULL CHECK (slot IN (0, 1)),
    media_id UUID NOT NULL,
    intent TEXT NOT NULL,
    committed BOOLEAN NOT NULL DEFAULT FALSE
);
CREATE INDEX idx_taxonomy_category_media_retain_attempts_owner
ON taxonomy_category_media_retain_attempts (tenant_id, term_id, presentation_revision);
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if !matches!(
            manager.get_database_backend(),
            DbBackend::Postgres | DbBackend::Sqlite
        ) {
            return Err(DbErr::Custom(
                "Category Media retain journal backend unsupported".into(),
            ));
        }
        let txn = manager.get_connection().begin().await?;
        txn.execute_unprepared(UP).await?;
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = manager.get_database_backend();
        let txn = manager.get_connection().begin().await?;
        match backend {
            DbBackend::Postgres => {
                txn.execute_unprepared(
                    "LOCK TABLE taxonomy_category_media_retain_attempts IN ACCESS EXCLUSIVE MODE",
                )
                .await?;
            }
            DbBackend::Sqlite => {
                txn.execute_unprepared("UPDATE taxonomy_category_media_retain_attempts SET committed=committed WHERE 1=0").await?;
            }
            _ => {
                return Err(DbErr::Custom(
                    "Category Media retain journal backend unsupported".into(),
                ));
            }
        }
        if txn
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM taxonomy_category_media_retain_attempts LIMIT 1".to_owned(),
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Custom(
                "Cannot discard Category Media retain recovery evidence".into(),
            ));
        }
        txn.execute_unprepared("DROP TABLE taxonomy_category_media_retain_attempts")
            .await?;
        txn.commit().await
    }
}
