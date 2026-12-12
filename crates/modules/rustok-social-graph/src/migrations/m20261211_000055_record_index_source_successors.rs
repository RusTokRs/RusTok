use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let (fingerprint_check, group_check, timestamp_type) = match manager.get_database_backend()
        {
            DatabaseBackend::Postgres => (
                "target_route ~ '^[0-9a-f]{64}$'",
                "successor_group ~ '^rustok-social-graph-index-g-[0-9a-f]{32}$'",
                "TIMESTAMPTZ",
            ),
            DatabaseBackend::Sqlite => (
                "length(target_route) = 64 AND target_route NOT GLOB '*[^0-9a-f]*'",
                "length(successor_group) = 60 AND substr(successor_group, 1, 28) = 'rustok-social-graph-index-g-' AND substr(successor_group, 29) NOT GLOB '*[^0-9a-f]*'",
                "TEXT",
            ),
            backend => {
                return Err(DbErr::Custom(format!(
                    "unsupported successor selection backend {backend:?}"
                )));
            }
        };
        manager.get_connection().execute_unprepared(&format!(
            "CREATE TABLE social_graph_index_source_successors (
                predecessor_group VARCHAR(191) NOT NULL,
                predecessor_generation BIGINT NOT NULL CHECK (predecessor_generation > 0 AND predecessor_generation % 2 = 1),
                successor_group VARCHAR(191) NOT NULL UNIQUE CHECK ({group_check}),
                target_route VARCHAR(64) NOT NULL CHECK ({fingerprint_check}),
                operator_id VARCHAR(191) NOT NULL CHECK (length(operator_id) > 0),
                selected_at {timestamp_type} NOT NULL DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (predecessor_group, predecessor_generation),
                CHECK (predecessor_group <> successor_group),
                FOREIGN KEY (predecessor_group, predecessor_generation)
                    REFERENCES social_graph_index_source_drain_observations(consumer_group, generation) ON DELETE RESTRICT
            )"
        )).await.map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let txn = manager.get_connection().begin().await?;
        let backend = manager.get_database_backend();
        match backend {
            DatabaseBackend::Postgres => txn.execute_unprepared(
                "LOCK TABLE social_graph_index_source_successors IN ACCESS EXCLUSIVE MODE",
            ).await?,
            DatabaseBackend::Sqlite => txn.execute_unprepared(
                "UPDATE social_graph_index_source_successors SET operator_id = operator_id WHERE 1 = 0",
            ).await?,
            other => return Err(DbErr::Custom(format!("unsupported successor selection backend {other:?}"))),
        };
        if txn
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM social_graph_index_source_successors LIMIT 1".to_owned(),
            ))
            .await?
            .is_some()
        {
            txn.rollback().await?;
            return Err(DbErr::Custom(
                "cannot drop retained route successor selections".into(),
            ));
        }
        txn.execute_unprepared("DROP TABLE social_graph_index_source_successors")
            .await?;
        txn.commit().await
    }
}
