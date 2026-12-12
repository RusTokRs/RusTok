use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let (digest_check, timestamp_type) = match manager.get_database_backend() {
            DatabaseBackend::Postgres => ("evidence_sha256 ~ '^[0-9a-f]{64}$'", "TIMESTAMPTZ"),
            DatabaseBackend::Sqlite => (
                "length(evidence_sha256) = 64 AND evidence_sha256 NOT GLOB '*[^0-9a-f]*'",
                "TEXT",
            ),
            backend => {
                return Err(DbErr::Custom(format!(
                    "unsupported route adoption backend {backend:?}"
                )));
            }
        };
        manager.get_connection().execute_unprepared(&format!(
            "CREATE TABLE social_graph_index_source_route_adoptions (
                consumer_group VARCHAR(191) PRIMARY KEY REFERENCES social_graph_index_source_routes(consumer_group) ON DELETE RESTRICT,
                operator_id VARCHAR(191) NOT NULL CHECK (length(operator_id) > 0),
                evidence_sha256 VARCHAR(64) NOT NULL CHECK ({digest_check}),
                adopted_at {timestamp_type} NOT NULL DEFAULT CURRENT_TIMESTAMP
            )"
        )).await.map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let transaction = manager.get_connection().begin().await?;
        let backend = manager.get_database_backend();
        match backend {
            DatabaseBackend::Postgres => transaction.execute_unprepared(
                "LOCK TABLE social_graph_index_source_route_adoptions IN ACCESS EXCLUSIVE MODE",
            ).await?,
            DatabaseBackend::Sqlite => transaction.execute_unprepared(
                "UPDATE social_graph_index_source_route_adoptions SET operator_id = operator_id WHERE 1 = 0",
            ).await?,
            other => return Err(DbErr::Custom(format!("unsupported route adoption backend {other:?}"))),
        };
        if transaction
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM social_graph_index_source_route_adoptions LIMIT 1".to_owned(),
            ))
            .await?
            .is_some()
        {
            transaction.rollback().await?;
            return Err(DbErr::Custom(
                "cannot drop retained Social Graph route adoption evidence".into(),
            ));
        }
        transaction
            .execute_unprepared("DROP TABLE social_graph_index_source_route_adoptions")
            .await?;
        transaction.commit().await
    }
}
