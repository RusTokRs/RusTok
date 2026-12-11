use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{DatabaseBackend, Statement};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let (uuid, bytes, timestamp, digest_len) = match manager.get_database_backend() {
            DatabaseBackend::Postgres => ("UUID", "BYTEA", "TIMESTAMPTZ", "octet_length"),
            DatabaseBackend::Sqlite => ("TEXT", "BLOB", "TEXT", "length"),
            backend => return Err(DbErr::Custom(format!("unsupported Social Graph source completion backend {backend:?}"))),
        };
        manager.get_connection().execute_unprepared(&format!(r#"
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
"#)).await.map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Dropping positive decisions while deliveries may still replay
        // would reopen poison admission. Require an explicit empty-table rollback.
        let db = manager.get_connection();
        let count = db.query_one_raw(Statement::from_string(
            manager.get_database_backend(),
            "SELECT COUNT(*) AS count FROM social_graph_index_source_completions".to_owned(),
        )).await?.ok_or_else(|| DbErr::Custom("source completion count missing".to_owned()))?
            .try_get::<i64>("", "count")?;
        if count != 0 {
            return Err(DbErr::Custom("cannot drop nonempty Social Graph physical completions".to_owned()));
        }
        db.execute_unprepared("DROP TABLE social_graph_index_source_completions").await.map(|_| ())
    }
}
