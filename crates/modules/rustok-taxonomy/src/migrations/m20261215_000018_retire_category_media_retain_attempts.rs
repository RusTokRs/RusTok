use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if !matches!(
            manager.get_database_backend(),
            DbBackend::Postgres | DbBackend::Sqlite
        ) {
            return Err(DbErr::Custom(
                "Category Media retain retirement backend unsupported".into(),
            ));
        }
        let txn = manager.get_connection().begin().await?;
        txn.execute_unprepared(
            "ALTER TABLE taxonomy_category_media_retain_attempts ADD COLUMN retired_by TEXT
             CHECK (retired_by IS NULL OR (NOT committed AND length(retired_by) > 0))",
        )
        .await?;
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
                    "Category Media retain retirement backend unsupported".into(),
                ));
            }
        }
        if txn.query_one_raw(Statement::from_string(backend,
            "SELECT 1 FROM taxonomy_category_media_retain_attempts WHERE retired_by IS NOT NULL LIMIT 1".to_owned(),
        )).await?.is_some() {
            return Err(DbErr::Custom("Cannot discard Category Media retain retirement evidence".into()));
        }
        txn.execute_unprepared(
            "ALTER TABLE taxonomy_category_media_retain_attempts DROP COLUMN retired_by",
        )
        .await?;
        txn.commit().await
    }
}
