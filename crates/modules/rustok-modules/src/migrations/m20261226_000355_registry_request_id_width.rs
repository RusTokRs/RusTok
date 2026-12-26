//! A deterministic publish-request identity is `rpr_` plus 64 hex digits.
//! Preserve the complete digest and existing receipts on both backends.
use crate::backend::SupportedBackend;
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

// All legacy bounded columns carrying the publish-request identity. Later
// receipt/staging tables use TEXT and already accept the full identifier.
const COLUMNS: &[(&str, &str)] = &[
    ("registry_publish_requests", "id"),
    ("registry_publish_request_translations", "request_id"),
    ("registry_module_releases", "request_id"),
    ("registry_governance_events", "request_id"),
    ("registry_validation_jobs", "request_id"),
    ("registry_validation_stages", "request_id"),
    ("registry_publication_evidence", "request_id"),
];

// PostgreSQL does not change column typmods while an UPDATE OF trigger
// references the column. Preserve the exact existing definitions and enabled
// modes of these four registered guards, not a replacement approximation.
const GUARDS: &[(&str, &str)] = &[
    (
        "registry_publish_requests",
        "registry_decision_request_identity_guard",
    ),
    ("registry_validation_jobs", "registry_request_parent_fence"),
    (
        "registry_validation_stages",
        "registry_request_parent_fence",
    ),
    (
        "registry_publication_evidence",
        "registry_request_parent_fence",
    ),
];

async fn resize(manager: &SchemaManager<'_>, width: u16) -> Result<(), DbErr> {
    if SupportedBackend::new(manager.get_database_backend())? != SupportedBackend::Postgres {
        // SQLite does not enforce VARCHAR length. Do not rebuild its tables
        // or disturb the existing foreign keys, triggers and immutable receipts.
        return Ok(());
    }
    let db = manager.get_connection();
    let tables = COLUMNS
        .iter()
        .map(|(table, _)| *table)
        .collect::<Vec<_>>()
        .join(", ");
    // No writer can observe the temporary DDL state. MigrationTrait runs
    // this whole operation transactionally; any failure restores the guards.
    db.execute_unprepared(&format!("LOCK TABLE {tables} IN ACCESS EXCLUSIVE MODE"))
        .await?;
    if width == 64 {
        for (table, column) in COLUMNS {
            db.execute_unprepared(&format!(
                "DO $$ BEGIN IF EXISTS (SELECT 1 FROM {table} WHERE length({column}) > 64) THEN RAISE EXCEPTION 'Registry request identities require the widened schema' USING ERRCODE = '23514'; END IF; END $$;"
            ))
            .await?;
        }
    }
    let mut guards = Vec::new();
    for (table, name) in GUARDS {
        let row = db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_get_triggerdef(oid) AS definition, tgenabled::text AS enabled FROM pg_trigger WHERE tgrelid = to_regclass($1) AND tgname = $2 AND NOT tgisinternal",
            [(*table).into(), (*name).into()],
        )).await?.ok_or_else(|| DbErr::Migration(format!("Missing registry guard {table}.{name}")))?;
        let definition: String = row.try_get("", "definition")?;
        let enabled: String = row.try_get("", "enabled")?;
        guards.push((*table, *name, definition, enabled));
        db.execute_unprepared(&format!("DROP TRIGGER {name} ON {table}"))
            .await?;
    }
    for (table, column) in COLUMNS {
        db.execute_unprepared(&format!(
            "ALTER TABLE {table} ALTER COLUMN {column} TYPE VARCHAR({width})"
        ))
        .await?;
    }
    for (table, name, definition, enabled) in guards {
        db.execute_unprepared(&definition).await?;
        let mode = match enabled.as_str() {
            "O" => "ENABLE",
            "A" => "ENABLE ALWAYS",
            "R" => "ENABLE REPLICA",
            "D" => "DISABLE",
            _ => {
                return Err(DbErr::Migration(format!(
                    "Invalid registry guard mode {table}.{name}"
                )));
            }
        };
        db.execute_unprepared(&format!("ALTER TABLE {table} {mode} TRIGGER {name}"))
            .await?;
    }
    Ok(())
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        resize(manager, 128).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        resize(manager, 64).await
    }
}
