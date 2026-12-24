//! Freeze the retired control plane before consumers stop reading legacy policy.
//! No old restriction or module-specific setting may be silently discarded.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

const LEGACY_POLICY_PRESENT: &str = "Channel module binding retirement requires operator review: existing disabled bindings or nonempty/invalid settings must be resolved before removing Channel module policy";

pub(super) const POSTGRES_REVIEW_SQL: &str = "SELECT COUNT(*) AS blocked FROM channel_module_bindings WHERE is_enabled IS NOT TRUE OR settings IS DISTINCT FROM '{}'::jsonb";
pub(super) const SQLITE_REVIEW_SQL: &str = "SELECT COUNT(*) AS blocked FROM channel_module_bindings WHERE CASE WHEN typeof(is_enabled) = 'integer' AND is_enabled = 1 AND json_valid(settings) THEN json(settings) <> '{}' ELSE 1 END";

pub(super) const POSTGRES_FREEZE: &str = r#"
CREATE FUNCTION channel_reject_retired_module_binding_write()
RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'Channel module bindings are retired; use Module Manager or Tenant'
        USING ERRCODE = '55000';
END;
$$ LANGUAGE plpgsql;
CREATE TRIGGER channel_retired_module_bindings_write
    BEFORE INSERT OR UPDATE ON channel_module_bindings
    FOR EACH STATEMENT EXECUTE FUNCTION channel_reject_retired_module_binding_write();
"#;
pub(super) const SQLITE_FREEZE: &str = r#"
CREATE TRIGGER channel_retired_module_bindings_insert
    BEFORE INSERT ON channel_module_bindings
    BEGIN SELECT RAISE(ABORT, 'Channel module bindings are retired; use Module Manager or Tenant'); END;
CREATE TRIGGER channel_retired_module_bindings_update
    BEFORE UPDATE ON channel_module_bindings
    BEGIN SELECT RAISE(ABORT, 'Channel module bindings are retired; use Module Manager or Tenant'); END;
"#;

/// Read-only startup proof; the retired writers may not be used on a host
/// whose migration was skipped, rolled back or whose freeze was removed.
#[cfg(test)]
pub(super) async fn require_retirement(db: &impl ConnectionTrait) -> Result<(), DbErr> {
    let backend = db.get_database_backend();
    let (journal, triggers, expected, review) = match backend {
        DbBackend::Postgres => (
            "SELECT COUNT(*) AS present FROM public.seaql_migrations WHERE version = $1",
            "SELECT COUNT(*) AS present FROM pg_catalog.pg_trigger WHERE tgrelid = 'public.channel_module_bindings'::regclass AND tgname = 'channel_retired_module_bindings_write' AND tgenabled IN ('O', 'A') AND NOT tgisinternal",
            1,
            POSTGRES_REVIEW_SQL,
        ),
        DbBackend::Sqlite => (
            "SELECT COUNT(*) AS present FROM seaql_migrations WHERE version = ?",
            "SELECT COUNT(*) AS present FROM sqlite_master WHERE type = 'trigger' AND tbl_name = 'channel_module_bindings' AND name IN ('channel_retired_module_bindings_insert', 'channel_retired_module_bindings_update')",
            2,
            SQLITE_REVIEW_SQL,
        ),
        _ => {
            return Err(DbErr::Custom(
                "Channel module binding retirement backend unsupported".into(),
            ));
        }
    };
    let missing = || {
        DbErr::Custom(
        "Required Channel module binding retirement migration is absent or incomplete; apply the approved migrations before startup".into()
    )
    };
    let observed = db
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            journal,
            [super::MODULE_BINDING_RETIREMENT_MIGRATION.into()],
        ))
        .await?
        .ok_or_else(missing)?
        .try_get::<i64>("", "present")?;
    if observed != 1 {
        return Err(missing());
    }
    let observed = db
        .query_one_raw(Statement::from_string(backend, triggers))
        .await?
        .ok_or_else(missing)?
        .try_get::<i64>("", "present")?;
    if observed != expected {
        return Err(missing());
    }
    let blocked = db
        .query_one_raw(Statement::from_string(backend, review))
        .await?
        .ok_or_else(missing)?
        .try_get::<i64>("", "blocked")?;
    if blocked != 0 {
        return Err(DbErr::Custom(LEGACY_POLICY_PRESENT.into()));
    }
    Ok(())
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let txn = manager.get_connection().begin().await?;
        let backend = txn.get_database_backend();
        let (review, freeze) = match backend {
            DbBackend::Postgres => {
                // Block concurrent old application writers between review and freeze.
                txn.execute_unprepared(
                    "LOCK TABLE channel_module_bindings IN SHARE ROW EXCLUSIVE MODE",
                )
                .await?;
                (POSTGRES_REVIEW_SQL, POSTGRES_FREEZE)
            }
            DbBackend::Sqlite => {
                // Acquire the writer before reviewing any stored row. No actual row
                // is changed, so no legacy policy or resolution generation is altered.
                txn.execute_unprepared(
                    "UPDATE channel_module_bindings SET settings = settings WHERE 0",
                )
                .await?;
                (SQLITE_REVIEW_SQL, SQLITE_FREEZE)
            }
            _ => {
                return Err(DbErr::Custom(
                    "Channel module binding retirement backend unsupported".into(),
                ));
            }
        };
        let blocked = txn
            .query_one_raw(Statement::from_string(backend, review))
            .await?
            .ok_or_else(|| {
                DbErr::Custom(
                    "Channel module binding retirement preflight returned no result".into(),
                )
            })?
            .try_get::<i64>("", "blocked")?;
        if blocked != 0 {
            txn.rollback().await?;
            return Err(DbErr::Custom(format!(
                "{LEGACY_POLICY_PRESENT} ({blocked} rows)"
            )));
        }
        // Keep existing neutral rows for explicit rollback; DELETE is allowed
        // so normal Channel FK cascades cannot be broken. No new binding or
        // mutation can make a previously neutral row into a restriction.
        txn.execute_unprepared(freeze).await?;
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let txn = manager.get_connection().begin().await?;
        match txn.get_database_backend() {
            DbBackend::Postgres => {
                txn.execute_unprepared(
                    "DROP TRIGGER channel_retired_module_bindings_write ON channel_module_bindings;
                 DROP FUNCTION channel_reject_retired_module_binding_write();",
                )
                .await?
            }
            DbBackend::Sqlite => {
                txn.execute_unprepared(
                    "DROP TRIGGER channel_retired_module_bindings_insert;
                 DROP TRIGGER channel_retired_module_bindings_update;",
                )
                .await?
            }
            _ => {
                return Err(DbErr::Custom(
                    "Channel module binding retirement backend unsupported".into(),
                ));
            }
        };
        txn.commit().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::Database;

    #[tokio::test]
    async fn retirement_preserves_legacy_denials_until_explicit_review_and_freezes_writers() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE channel_module_bindings (id TEXT PRIMARY KEY, is_enabled INTEGER NOT NULL, settings TEXT NOT NULL)")
            .await.unwrap();
        db.execute_unprepared("INSERT INTO channel_module_bindings VALUES ('neutral', 1, ' { } '), ('disabled', 0, '{}'), ('configured', 1, '{\"x\":1}'), ('malformed', 1, 'invalid')")
            .await.unwrap();
        let manager = SchemaManager::new(&db);
        let error = Migration.up(&manager).await.unwrap_err();
        assert!(error.to_string().contains("operator review"));
        let blocked = db
            .query_one_raw(Statement::from_string(DbBackend::Sqlite, SQLITE_REVIEW_SQL))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "blocked")
            .unwrap();
        assert_eq!(blocked, 3);
        // The failed migration made no changes; only an explicit operator
        // review in the fixture removes the meaningful historical rows.
        db.execute_unprepared("DELETE FROM channel_module_bindings WHERE id <> 'neutral'")
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TABLE seaql_migrations(version TEXT PRIMARY KEY, applied_at BIGINT)",
        )
        .await
        .unwrap();
        assert!(require_retirement(&db).await.is_err());
        Migration.up(&manager).await.unwrap();
        assert!(
            require_retirement(&db).await.is_err(),
            "freeze without journal is not sufficient"
        );
        db.execute_unprepared(&format!(
            "INSERT INTO seaql_migrations VALUES ('{}', 1)",
            super::super::MODULE_BINDING_RETIREMENT_MIGRATION
        ))
        .await
        .unwrap();
        require_retirement(&db).await.unwrap();
        assert!(
            db.execute_unprepared("INSERT INTO channel_module_bindings VALUES ('new',1,'{}')")
                .await
                .is_err()
        );
        assert!(
            db.execute_unprepared(
                "UPDATE channel_module_bindings SET is_enabled = 0 WHERE id = 'neutral'"
            )
            .await
            .is_err()
        );
        assert!(
            db.query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT id FROM channel_module_bindings WHERE id = 'neutral'"
            ))
            .await
            .unwrap()
            .is_some()
        );
        Migration.down(&manager).await.unwrap();
        assert!(
            require_retirement(&db).await.is_err(),
            "journal without freeze is not sufficient"
        );
        db.execute_unprepared(
            "UPDATE channel_module_bindings SET is_enabled = 0 WHERE id = 'neutral'",
        )
        .await
        .unwrap();
    }
}
