use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let timestamp = match manager.get_database_backend() {
            DatabaseBackend::Postgres => "TIMESTAMPTZ",
            DatabaseBackend::Sqlite => "TEXT",
            backend => {
                return Err(DbErr::Custom(format!(
                    "unsupported namespace transition backend {backend:?}"
                )));
            }
        };
        let txn = manager.get_connection().begin().await?;
        txn.execute_unprepared(
            "CREATE UNIQUE INDEX uq_sg_index_successor_transition ON social_graph_index_source_successors (predecessor_group, predecessor_generation, successor_group)"
        ).await?;
        txn.execute_unprepared(&format!(
            "CREATE TABLE social_graph_index_source_transitions (
                predecessor_group VARCHAR(191) PRIMARY KEY REFERENCES social_graph_index_source_routes(consumer_group) ON DELETE RESTRICT,
                predecessor_generation BIGINT NOT NULL CHECK (predecessor_generation > 0 AND predecessor_generation % 2 = 1),
                successor_group VARCHAR(191) NOT NULL UNIQUE REFERENCES social_graph_index_source_target_admissions(successor_group) ON DELETE RESTRICT,
                operator_id VARCHAR(191) NOT NULL CHECK (length(operator_id) > 0),
                transitioned_at {timestamp} NOT NULL DEFAULT CURRENT_TIMESTAMP,
                CHECK (predecessor_group <> successor_group),
                FOREIGN KEY (predecessor_group, predecessor_generation, successor_group)
                    REFERENCES social_graph_index_source_successors(predecessor_group, predecessor_generation, successor_group) ON DELETE RESTRICT,
                FOREIGN KEY (successor_group) REFERENCES social_graph_index_source_routes(consumer_group) ON DELETE RESTRICT
            )"
        )).await?;
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let txn = manager.get_connection().begin().await?;
        let backend = manager.get_database_backend();
        match backend {
            DatabaseBackend::Postgres => txn.execute_unprepared(
                "LOCK TABLE social_graph_index_source_transitions IN ACCESS EXCLUSIVE MODE",
            ).await?,
            DatabaseBackend::Sqlite => txn.execute_unprepared(
                "UPDATE social_graph_index_source_transitions SET operator_id = operator_id WHERE 1 = 0",
            ).await?,
            other => return Err(DbErr::Custom(format!("unsupported namespace transition backend {other:?}"))),
        };
        if txn
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM social_graph_index_source_transitions LIMIT 1".to_owned(),
            ))
            .await?
            .is_some()
        {
            txn.rollback().await?;
            return Err(DbErr::Custom(
                "cannot drop retained namespace transitions".into(),
            ));
        }
        txn.execute_unprepared("DROP TABLE social_graph_index_source_transitions")
            .await?;
        txn.execute_unprepared("DROP INDEX uq_sg_index_successor_transition")
            .await?;
        txn.commit().await
    }
}
