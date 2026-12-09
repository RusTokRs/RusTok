use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let id = match manager.get_database_backend() {
            DbBackend::Postgres => "UUID",
            DbBackend::Sqlite => "TEXT",
            other => {
                return Err(DbErr::Custom(format!(
                    "Unsupported Channel database: {other:?}"
                )));
            }
        };
        let txn = manager.get_connection().begin().await?;
        txn.execute_unprepared(&format!(
            "CREATE TABLE channel_translation_clock (
                tenant_id {id} PRIMARY KEY REFERENCES tenants(id) ON DELETE CASCADE,
                position BIGINT NOT NULL CHECK (position BETWEEN 1 AND 9223372036854775806)
             );
             CREATE TABLE channel_translation_changes (
                tenant_id {id} NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
                position BIGINT NOT NULL CHECK (position BETWEEN 1 AND 9223372036854775806),
                kind INTEGER NOT NULL CHECK (kind IN (1, 2)),
                resource_id {id} NOT NULL,
                locale VARCHAR(32),
                deleted BOOLEAN NOT NULL DEFAULT FALSE,
                PRIMARY KEY (tenant_id, position)
             );
             CREATE INDEX ix_channel_translation_changes_resource
                ON channel_translation_changes(tenant_id, kind, resource_id, position DESC);
             CREATE INDEX ix_channel_translation_changes_locale
                ON channel_translation_changes(tenant_id, kind, resource_id, locale, position DESC);
             INSERT INTO channel_translation_changes(tenant_id, position, kind, resource_id)
             SELECT tenant_id, ROW_NUMBER() OVER (PARTITION BY tenant_id ORDER BY kind, id), kind, id
             FROM (
                SELECT tenant_id, 1 AS kind, id FROM channels
                UNION ALL
                SELECT tenant_id, 2 AS kind, id FROM channel_resolution_policy_sets
             ) owners;
             INSERT INTO channel_translation_clock(tenant_id, position)
             SELECT tenant_id, MAX(position) FROM channel_translation_changes GROUP BY tenant_id;"
        )).await?;
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let txn = manager.get_connection().begin().await?;
        txn.execute_unprepared(
            "DROP TABLE channel_translation_changes; DROP TABLE channel_translation_clock;",
        )
        .await?;
        txn.commit().await
    }
}
