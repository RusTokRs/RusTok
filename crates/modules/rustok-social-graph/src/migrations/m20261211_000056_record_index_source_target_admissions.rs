use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let (boundary_type, timestamp_type) = match manager.get_database_backend() {
            DatabaseBackend::Postgres => ("JSONB", "TIMESTAMPTZ"),
            DatabaseBackend::Sqlite => ("TEXT", "TEXT"),
            backend => {
                return Err(DbErr::Custom(format!(
                    "unsupported target admission backend {backend:?}"
                )));
            }
        };
        manager.get_connection().execute_unprepared(&format!(
            "CREATE TABLE social_graph_index_source_target_admissions (
                successor_group VARCHAR(191) PRIMARY KEY REFERENCES social_graph_index_source_successors(successor_group) ON DELETE RESTRICT,
                operator_id VARCHAR(191) NOT NULL CHECK (length(operator_id) > 0),
                boundary {boundary_type} NOT NULL,
                admitted_at {timestamp_type} NOT NULL DEFAULT CURRENT_TIMESTAMP
            )"
        )).await.map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let txn = manager.get_connection().begin().await?;
        let backend = manager.get_database_backend();
        match backend {
            DatabaseBackend::Postgres => txn.execute_unprepared(
                "LOCK TABLE social_graph_index_source_target_admissions IN ACCESS EXCLUSIVE MODE",
            ).await?,
            DatabaseBackend::Sqlite => txn.execute_unprepared(
                "UPDATE social_graph_index_source_target_admissions SET operator_id = operator_id WHERE 1 = 0",
            ).await?,
            other => return Err(DbErr::Custom(format!("unsupported target admission backend {other:?}"))),
        };
        if txn
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM social_graph_index_source_target_admissions LIMIT 1".to_owned(),
            ))
            .await?
            .is_some()
        {
            txn.rollback().await?;
            return Err(DbErr::Custom(
                "cannot drop retained successor target admissions".into(),
            ));
        }
        txn.execute_unprepared("DROP TABLE social_graph_index_source_target_admissions")
            .await?;
        txn.commit().await
    }
}
