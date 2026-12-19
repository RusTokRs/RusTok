//! Taxonomy assignment UUIDs are never reused, including release-before-retain.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = manager.get_database_backend();
        let txn = manager.get_connection().begin().await?;
        match backend {
            DbBackend::Postgres => {
                txn.execute_unprepared(
                    "LOCK TABLE media_asset_reference_holds IN ACCESS EXCLUSIVE MODE",
                )
                .await?;
            }
            DbBackend::Sqlite => {
                txn.execute_unprepared(
                    "UPDATE media_asset_reference_holds SET owner_module=owner_module WHERE 1=0",
                )
                .await?;
            }
            _ => {
                return Err(DbErr::Migration(
                    "Unsupported Taxonomy reference generation backend".into(),
                ));
            }
        }
        // No foreign key: a retired generation must survive deletion of its
        // asset or tenant to refuse a delayed command after restoration.
        txn.execute_unprepared(
            "CREATE TABLE media_taxonomy_reference_generations (
                reference_id UUID PRIMARY KEY NOT NULL,
                tenant_id UUID NOT NULL,
                media_id UUID NOT NULL,
                retired BOOLEAN NOT NULL DEFAULT FALSE
            );
            INSERT INTO media_taxonomy_reference_generations (reference_id,tenant_id,media_id)
                SELECT reference_id,tenant_id,media_id FROM media_asset_reference_holds
                WHERE owner_module='taxonomy';",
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
                    "LOCK TABLE media_taxonomy_reference_generations IN ACCESS EXCLUSIVE MODE",
                )
                .await?;
            }
            DbBackend::Sqlite => {
                txn.execute_unprepared(
                    "UPDATE media_taxonomy_reference_generations SET retired=retired WHERE 1=0",
                )
                .await?;
            }
            _ => {
                return Err(DbErr::Migration(
                    "Unsupported Taxonomy reference generation backend".into(),
                ));
            }
        }
        if txn
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM media_taxonomy_reference_generations LIMIT 1".to_owned(),
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "Cannot discard Taxonomy reference generation history".into(),
            ));
        }
        txn.execute_unprepared("DROP TABLE media_taxonomy_reference_generations")
            .await?;
        txn.commit().await
    }
}
