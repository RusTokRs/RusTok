use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let (evidence_type, timestamp_type) = match manager.get_database_backend() {
            DatabaseBackend::Postgres => ("JSONB", "TIMESTAMPTZ"),
            DatabaseBackend::Sqlite => ("TEXT", "TEXT"),
            backend => {
                return Err(DbErr::Custom(format!(
                    "unsupported drain observation backend {backend:?}"
                )));
            }
        };
        manager.get_connection().execute_unprepared(&format!(
            "CREATE TABLE social_graph_index_source_drain_observations (
                consumer_group VARCHAR(191) NOT NULL,
                generation BIGINT NOT NULL CHECK (generation > 0 AND generation % 2 = 1),
                operator_id VARCHAR(191) NOT NULL CHECK (length(operator_id) > 0),
                evidence {evidence_type} NOT NULL,
                observed_at {timestamp_type} NOT NULL DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (consumer_group, generation),
                FOREIGN KEY (consumer_group, generation) REFERENCES social_graph_index_source_admission_changes(consumer_group, generation) ON DELETE RESTRICT
            )"
        )).await.map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let txn = manager.get_connection().begin().await?;
        let backend = manager.get_database_backend();
        match backend {
            DatabaseBackend::Postgres => txn.execute_unprepared(
                "LOCK TABLE social_graph_index_source_drain_observations IN ACCESS EXCLUSIVE MODE",
            ).await?,
            DatabaseBackend::Sqlite => txn.execute_unprepared(
                "UPDATE social_graph_index_source_drain_observations SET operator_id = operator_id WHERE 1 = 0",
            ).await?,
            other => return Err(DbErr::Custom(format!("unsupported drain observation backend {other:?}"))),
        };
        if txn
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM social_graph_index_source_drain_observations LIMIT 1".to_owned(),
            ))
            .await?
            .is_some()
        {
            txn.rollback().await?;
            return Err(DbErr::Custom(
                "cannot drop retained route drain observations".into(),
            ));
        }
        txn.execute_unprepared("DROP TABLE social_graph_index_source_drain_observations")
            .await?;
        txn.commit().await
    }
}
