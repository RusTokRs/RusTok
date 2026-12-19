use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let (uuid, bytes, timestamp, digest_len) = match manager.get_database_backend() {
            DatabaseBackend::Postgres => ("UUID", "BYTEA", "TIMESTAMPTZ", "octet_length"),
            DatabaseBackend::Sqlite => ("TEXT", "BLOB", "TEXT", "length"),
            backend => {
                return Err(DbErr::Custom(format!(
                    "unsupported Social Graph source completion backend {backend:?}"
                )));
            }
        };
        let transaction = manager.get_connection().begin().await?;
        transaction
            .execute_unprepared(&format!(
                r#"
CREATE TABLE social_graph_index_source_completions (
    consumer_group VARCHAR(191) NOT NULL,
    source_stream VARCHAR(191) NOT NULL,
    source_topic VARCHAR(191) NOT NULL,
    source_partition INTEGER NOT NULL CHECK (source_partition > 0),
    source_offset BIGINT NOT NULL CHECK (source_offset >= 0),
    tenant_id {uuid} NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    event_id {uuid} NOT NULL,
    payload_sha256 {bytes} NOT NULL CHECK ({digest_len}(payload_sha256) = 32),
    completed_at {timestamp} NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (consumer_group, source_stream, source_topic, source_partition, source_offset)
);
CREATE INDEX idx_social_graph_index_source_completions_tenant
    ON social_graph_index_source_completions (tenant_id);
"#
            ))
            .await?;
        transaction.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Dropping positive decisions while deliveries may still replay
        // would reopen poison admission. Require an explicit empty-table rollback.
        let transaction = manager.get_connection().begin().await?;
        let backend = manager.get_database_backend();
        match backend {
            DatabaseBackend::Postgres => {
                // Exclude a concurrent projection commit between the emptiness
                // check and DDL. No old worker may continue across downgrade.
                transaction
                    .execute_unprepared(
                        "LOCK TABLE social_graph_index_source_completions IN ACCESS EXCLUSIVE MODE",
                    )
                    .await?;
            }
            DatabaseBackend::Sqlite => {
                transaction.execute_unprepared(
                    "UPDATE social_graph_index_source_completions SET source_offset = source_offset WHERE 1 = 0",
                ).await?;
            }
            backend => {
                return Err(DbErr::Custom(format!(
                    "unsupported Social Graph source completion backend {backend:?}"
                )));
            }
        }
        let nonempty = transaction
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM social_graph_index_source_completions LIMIT 1".to_owned(),
            ))
            .await?
            .is_some();
        if nonempty {
            transaction.rollback().await?;
            return Err(DbErr::Custom(
                "cannot drop nonempty Social Graph physical completions".to_owned(),
            ));
        }
        transaction
            .execute_unprepared("DROP TABLE social_graph_index_source_completions")
            .await?;
        transaction.commit().await
    }
}
