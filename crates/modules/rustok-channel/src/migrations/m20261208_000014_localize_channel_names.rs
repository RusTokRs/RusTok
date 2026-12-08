use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{self, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let id_type = match manager.get_database_backend() {
            sea_orm::DbBackend::Postgres => "UUID",
            sea_orm::DbBackend::Sqlite => "TEXT",
            other => {
                return Err(DbErr::Custom(format!(
                    "Unsupported Channel database: {other:?}"
                )));
            }
        };
        let txn = manager.get_connection().begin().await?;
        for (parent, child, id) in OWNERS {
            txn.execute_unprepared(&format!(
                "CREATE UNIQUE INDEX IF NOT EXISTS uq_{parent}_tenant_id_id ON {parent}(tenant_id, id);
                 CREATE TABLE {child} (
                    tenant_id {id_type} NOT NULL,
                    {id} {id_type} NOT NULL,
                    locale VARCHAR(32) NOT NULL CHECK (length(locale) BETWEEN 1 AND 32),
                    name VARCHAR(255) NOT NULL CHECK (length(name) <= 255 AND length(trim(name)) > 0),
                    PRIMARY KEY (tenant_id, {id}, locale),
                    FOREIGN KEY (tenant_id, {id}) REFERENCES {parent}(tenant_id, id) ON DELETE CASCADE ON UPDATE CASCADE
                 );
                 INSERT INTO {child}(tenant_id, {id}, locale, name)
                 SELECT tenant_id, id, 'und', name FROM {parent};
                 ALTER TABLE {parent} DROP COLUMN name;"
            )).await?;
        }
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let txn = manager.get_connection().begin().await?;
        for (parent, child, id) in OWNERS {
            // A single column cannot represent translations or their provenance.
            if txn
                .query_one_raw(sea_orm::Statement::from_string(
                    manager.get_database_backend(),
                    format!("SELECT 1 FROM {child} WHERE locale <> 'und' LIMIT 1"),
                ))
                .await?
                .is_some()
            {
                return Err(DbErr::Custom(format!(
                    "Cannot collapse localized {parent} names without losing translations"
                )));
            }
            txn.execute_unprepared(&format!(
                "ALTER TABLE {parent} ADD COLUMN name VARCHAR(255) NOT NULL DEFAULT '';
                 UPDATE {parent} SET name = COALESCE((
                     SELECT name FROM {child}
                     WHERE {child}.tenant_id = {parent}.tenant_id AND {child}.{id} = {parent}.id
                 ), slug);
                 DROP TABLE {child};"
            ))
            .await?;
        }
        txn.commit().await
    }
}

const OWNERS: [(&str, &str, &str); 2] = [
    ("channels", "channel_translations", "channel_id"),
    (
        "channel_resolution_policy_sets",
        "channel_resolution_policy_set_translations",
        "policy_set_id",
    ),
];
