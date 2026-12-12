use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let fingerprint_check = match manager.get_database_backend() {
            DatabaseBackend::Postgres => "route_fingerprint ~ '^[0-9a-f]{64}$'",
            DatabaseBackend::Sqlite => {
                "length(route_fingerprint) = 64 AND route_fingerprint NOT GLOB '*[^0-9a-f]*'"
            }
            backend => {
                return Err(DbErr::Custom(format!(
                    "unsupported Social Graph source route backend {backend:?}"
                )));
            }
        };
        manager
            .get_connection()
            .execute_unprepared(&format!(
                "CREATE TABLE social_graph_index_source_routes (
                consumer_group VARCHAR(191) PRIMARY KEY,
                route_fingerprint VARCHAR(64) NOT NULL CHECK ({fingerprint_check})
            )"
            ))
            .await
            .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let transaction = manager.get_connection().begin().await?;
        let backend = manager.get_database_backend();
        match backend {
            DatabaseBackend::Postgres => transaction.execute_unprepared(
                "LOCK TABLE social_graph_index_source_routes IN ACCESS EXCLUSIVE MODE",
            ).await?,
            DatabaseBackend::Sqlite => transaction.execute_unprepared(
                "UPDATE social_graph_index_source_routes SET route_fingerprint = route_fingerprint WHERE 1 = 0",
            ).await?,
            other => return Err(DbErr::Custom(format!("unsupported Social Graph source route backend {other:?}"))),
        };
        if transaction
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM social_graph_index_source_routes LIMIT 1".to_owned(),
            ))
            .await?
            .is_some()
        {
            transaction.rollback().await?;
            return Err(DbErr::Custom(
                "cannot drop nonempty Social Graph physical route bindings".into(),
            ));
        }
        transaction
            .execute_unprepared("DROP TABLE social_graph_index_source_routes")
            .await?;
        transaction.commit().await
    }
}
