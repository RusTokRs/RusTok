use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let timestamp_type = match manager.get_database_backend() {
            DatabaseBackend::Postgres => "TIMESTAMPTZ",
            DatabaseBackend::Sqlite => "TEXT",
            backend => {
                return Err(DbErr::Custom(format!(
                    "unsupported source admission backend {backend:?}"
                )));
            }
        };
        manager.get_connection().execute_unprepared(&format!(
            "CREATE TABLE social_graph_index_source_admission_changes (
                consumer_group VARCHAR(191) NOT NULL REFERENCES social_graph_index_source_routes(consumer_group) ON DELETE RESTRICT,
                generation BIGINT NOT NULL CHECK (generation > 0),
                operator_id VARCHAR(191) NOT NULL CHECK (length(operator_id) > 0),
                changed_at {timestamp_type} NOT NULL DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (consumer_group, generation)
            )"
        )).await.map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let transaction = manager.get_connection().begin().await?;
        let backend = manager.get_database_backend();
        match backend {
            DatabaseBackend::Postgres => transaction.execute_unprepared(
                "LOCK TABLE social_graph_index_source_admission_changes IN ACCESS EXCLUSIVE MODE",
            ).await?,
            DatabaseBackend::Sqlite => transaction.execute_unprepared(
                "UPDATE social_graph_index_source_admission_changes SET operator_id = operator_id WHERE 1 = 0",
            ).await?,
            other => return Err(DbErr::Custom(format!("unsupported source admission backend {other:?}"))),
        };
        if transaction
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM social_graph_index_source_admission_changes LIMIT 1".to_owned(),
            ))
            .await?
            .is_some()
        {
            transaction.rollback().await?;
            return Err(DbErr::Custom(
                "cannot drop retained physical route admission generations".into(),
            ));
        }
        transaction
            .execute_unprepared("DROP TABLE social_graph_index_source_admission_changes")
            .await?;
        transaction.commit().await
    }
}
