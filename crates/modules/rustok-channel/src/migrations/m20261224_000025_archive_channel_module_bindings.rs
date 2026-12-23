//! Archive the now-neutral legacy policy outside the runtime schema. All rows
//! survive later Channel deletion. Downgrade refuses to discard orphan history.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};

use super::m20260325_000003_create_channel_module_bindings;
use super::m20261224_000024_retire_channel_module_bindings::{
    POSTGRES_FREEZE, POSTGRES_REVIEW_SQL, SQLITE_FREEZE, SQLITE_REVIEW_SQL,
};

#[derive(DeriveMigrationName)]
pub struct Migration;

const COPY: &str = "CREATE TABLE retired_channel_module_bindings AS SELECT id, channel_id, module_slug, is_enabled, settings, created_at, updated_at FROM channel_module_bindings";
const RESTORE: &str = "INSERT INTO channel_module_bindings (id, channel_id, module_slug, is_enabled, settings, created_at, updated_at) SELECT id, channel_id, module_slug, is_enabled, settings, created_at, updated_at FROM retired_channel_module_bindings";
const POSTGRES_ARCHIVE_FREEZE: &str = r#"
CREATE FUNCTION channel_reject_archived_module_binding_write()
RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'Channel module binding history is read-only' USING ERRCODE = '55000';
END;
$$ LANGUAGE plpgsql;
CREATE TRIGGER channel_archived_module_bindings_write BEFORE INSERT OR UPDATE OR DELETE OR TRUNCATE ON retired_channel_module_bindings
FOR EACH STATEMENT EXECUTE FUNCTION channel_reject_archived_module_binding_write();
"#;
const SQLITE_ARCHIVE_FREEZE: &str = r#"
CREATE TRIGGER channel_archived_module_bindings_insert BEFORE INSERT ON retired_channel_module_bindings
BEGIN SELECT RAISE(ABORT, 'Channel module binding history is read-only'); END;
CREATE TRIGGER channel_archived_module_bindings_update BEFORE UPDATE ON retired_channel_module_bindings
BEGIN SELECT RAISE(ABORT, 'Channel module binding history is read-only'); END;
CREATE TRIGGER channel_archived_module_bindings_delete BEFORE DELETE ON retired_channel_module_bindings
BEGIN SELECT RAISE(ABORT, 'Channel module binding history is read-only'); END;
"#;
const PG_LIVE_FREEZE: &str = "SELECT COUNT(*) AS count FROM pg_catalog.pg_trigger WHERE tgrelid = 'channel_module_bindings'::regclass AND tgname = 'channel_retired_module_bindings_write' AND tgenabled IN ('O', 'A') AND NOT tgisinternal";
const SQLITE_LIVE_FREEZE: &str = "SELECT COUNT(*) AS count FROM sqlite_master WHERE type = 'trigger' AND tbl_name = 'channel_module_bindings' AND name IN ('channel_retired_module_bindings_insert', 'channel_retired_module_bindings_update')";
const PG_ARCHIVE_PROOF: &str = "SELECT COUNT(*) AS count FROM pg_catalog.pg_trigger WHERE tgrelid = 'retired_channel_module_bindings'::regclass AND tgname = 'channel_archived_module_bindings_write' AND tgenabled IN ('O', 'A') AND NOT tgisinternal";
const SQLITE_ARCHIVE_PROOF: &str = "SELECT COUNT(*) AS count FROM sqlite_master WHERE type = 'trigger' AND tbl_name = 'retired_channel_module_bindings' AND name IN ('channel_archived_module_bindings_insert', 'channel_archived_module_bindings_update', 'channel_archived_module_bindings_delete')";
const PG_LIVE_PRESENT: &str = "SELECT CASE WHEN to_regclass('channel_module_bindings') IS NULL THEN 0 ELSE 1 END::bigint AS count";
const SQLITE_LIVE_PRESENT: &str = "SELECT COUNT(*) AS count FROM sqlite_master WHERE type = 'table' AND name = 'channel_module_bindings'";

fn unsupported() -> DbErr {
    DbErr::Custom("Channel module binding archive backend unsupported".into())
}
fn incomplete() -> DbErr {
    DbErr::Custom("Required Channel module binding archive is absent, incomplete, or not read-only; apply approved migrations before startup".into())
}

async fn count(db: &impl ConnectionTrait, sql: &str) -> Result<i64, DbErr> {
    db.query_one_raw(Statement::from_string(db.get_database_backend(), sql))
        .await?
        .ok_or_else(incomplete)?
        .try_get("", "count")
}

async fn check_neutral(db: &impl ConnectionTrait, archive: bool) -> Result<(), DbErr> {
    let sql = match db.get_database_backend() {
        DbBackend::Postgres => POSTGRES_REVIEW_SQL,
        DbBackend::Sqlite => SQLITE_REVIEW_SQL,
        _ => return Err(unsupported()),
    };
    let sql = if archive {
        sql.replace("channel_module_bindings", "retired_channel_module_bindings")
    } else {
        sql.into()
    };
    if count(db, &sql.replace("AS blocked", "AS count")).await? != 0 {
        return Err(DbErr::Custom("Meaningful legacy Channel module policy requires operator review; no history was discarded".into()));
    }
    Ok(())
}

async fn check_archive(db: &impl ConnectionTrait) -> Result<(), DbErr> {
    let (live, proof, expected) = match db.get_database_backend() {
        DbBackend::Postgres => (PG_LIVE_PRESENT, PG_ARCHIVE_PROOF, 1),
        DbBackend::Sqlite => (SQLITE_LIVE_PRESENT, SQLITE_ARCHIVE_PROOF, 3),
        _ => return Err(unsupported()),
    };
    if count(db, live).await? != 0 || count(db, proof).await? != expected {
        return Err(incomplete());
    }
    check_neutral(db, true).await
}

pub(super) async fn require_archive(db: &impl ConnectionTrait) -> Result<(), DbErr> {
    // Use the journal of the actual selected schema, never another database.
    let sql = match db.get_database_backend() {
        DbBackend::Postgres => {
            "SELECT COUNT(*) AS count FROM seaql_migrations WHERE version IN ($1, $2)"
        }
        DbBackend::Sqlite => {
            "SELECT COUNT(*) AS count FROM seaql_migrations WHERE version IN (?, ?)"
        }
        _ => return Err(unsupported()),
    };
    let recorded: i64 = db
        .query_one_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            sql,
            [
                super::MODULE_BINDING_RETIREMENT_MIGRATION.into(),
                super::MODULE_BINDING_ARCHIVE_MIGRATION.into(),
            ],
        ))
        .await?
        .ok_or_else(incomplete)?
        .try_get("", "count")?;
    if recorded != 2 {
        return Err(incomplete());
    }
    check_archive(db).await
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let txn = manager.get_connection().begin().await?;
        let (freeze, expected, archive_freeze) = match txn.get_database_backend() {
            DbBackend::Postgres => {
                txn.execute_unprepared(
                    "LOCK TABLE channel_module_bindings IN ACCESS EXCLUSIVE MODE",
                )
                .await?;
                (PG_LIVE_FREEZE, 1, POSTGRES_ARCHIVE_FREEZE)
            }
            DbBackend::Sqlite => {
                txn.execute_unprepared(
                    "UPDATE channel_module_bindings SET settings = settings WHERE 0",
                )
                .await?;
                (SQLITE_LIVE_FREEZE, 2, SQLITE_ARCHIVE_FREEZE)
            }
            _ => return Err(unsupported()),
        };
        if count(&txn, freeze).await? != expected {
            return Err(incomplete());
        }
        check_neutral(&txn, false).await?;
        // The archive intentionally has no FK to channels: deletion of a live
        // frontend must not erase historical evidence or fail on a freeze.
        txn.execute_unprepared(COPY).await?;
        let original = count(
            &txn,
            "SELECT COUNT(*) AS count FROM channel_module_bindings",
        )
        .await?;
        if original
            != count(
                &txn,
                "SELECT COUNT(*) AS count FROM retired_channel_module_bindings",
            )
            .await?
        {
            return Err(incomplete());
        }
        txn.execute_unprepared("CREATE UNIQUE INDEX retired_channel_module_bindings_id ON retired_channel_module_bindings (id)").await?;
        txn.execute_unprepared(archive_freeze).await?;
        txn.execute_unprepared("DROP TABLE channel_module_bindings")
            .await?;
        if txn.get_database_backend() == DbBackend::Postgres {
            txn.execute_unprepared("DROP FUNCTION channel_reject_retired_module_binding_write()")
                .await?;
        }
        check_archive(&txn).await?;
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let txn = manager.get_connection().begin().await?;
        match txn.get_database_backend() {
            DbBackend::Postgres => {
                txn.execute_unprepared("LOCK TABLE retired_channel_module_bindings IN ACCESS EXCLUSIVE MODE; LOCK TABLE channels IN SHARE ROW EXCLUSIVE MODE").await?;
            }
            DbBackend::Sqlite => {
                // DDL acquires the SQLite writer without changing archived records.
                txn.execute_unprepared("CREATE TABLE channel_archive_rollback_fence (id INTEGER)")
                    .await?;
            }
            _ => return Err(unsupported()),
        };
        check_archive(&txn).await?;
        if count(&txn, "SELECT COUNT(*) AS count FROM retired_channel_module_bindings AS a WHERE NOT EXISTS (SELECT 1 FROM channels AS c WHERE c.id = a.channel_id)").await? != 0 {
            return Err(DbErr::Custom("Channel archive has deleted identities; downgrade requires an explicit historical-data decision".into()));
        }
        let schema = SchemaManager::new(&txn);
        m20260325_000003_create_channel_module_bindings::Migration
            .up(&schema)
            .await?;
        txn.execute_unprepared(RESTORE).await?;
        if count(
            &txn,
            "SELECT COUNT(*) AS count FROM channel_module_bindings",
        )
        .await?
            != count(
                &txn,
                "SELECT COUNT(*) AS count FROM retired_channel_module_bindings",
            )
            .await?
        {
            return Err(incomplete());
        }
        match txn.get_database_backend() {
            DbBackend::Postgres => {
                txn.execute_unprepared(POSTGRES_FREEZE).await?;
                txn.execute_unprepared("CREATE TRIGGER channel_module_bindings_resolution_invalidation_generation AFTER INSERT OR UPDATE OR DELETE ON channel_module_bindings FOR EACH STATEMENT EXECUTE FUNCTION channel_bump_resolution_invalidation_generation()").await?;
                txn.execute_unprepared("DROP TABLE retired_channel_module_bindings; DROP FUNCTION channel_reject_archived_module_binding_write()").await?;
            }
            DbBackend::Sqlite => {
                txn.execute_unprepared(SQLITE_FREEZE).await?;
                for (event, action) in [
                    ("insert", "INSERT"),
                    ("update", "UPDATE"),
                    ("delete", "DELETE"),
                ] {
                    txn.execute_unprepared(&format!("CREATE TRIGGER channel_module_bindings_resolution_invalidation_generation_{event} AFTER {action} ON channel_module_bindings BEGIN
                        UPDATE channel_resolution_invalidation_state SET generation = generation + 1, updated_at = CURRENT_TIMESTAMP WHERE scope = 'resolution' AND typeof(generation) = 'integer' AND generation >= 0 AND generation < 9223372036854775807;
                        SELECT CASE WHEN changes() <> 1 THEN RAISE(ABORT, 'Channel resolution generation unavailable') END; END")).await?;
                }
                txn.execute_unprepared("DROP TABLE retired_channel_module_bindings; DROP TABLE channel_archive_rollback_fence").await?;
            }
            _ => return Err(unsupported()),
        }
        txn.commit().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::Database;

    #[tokio::test]
    async fn archive_preserves_rows_after_channel_deletion_and_refuses_lossy_rollback() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE channels(id TEXT PRIMARY KEY);
             INSERT INTO channels VALUES ('web');
             CREATE TABLE channel_resolution_invalidation_state(scope TEXT PRIMARY KEY, generation INTEGER, updated_at TEXT);
             INSERT INTO channel_resolution_invalidation_state VALUES ('resolution', 1, CURRENT_TIMESTAMP);
             CREATE TABLE seaql_migrations(version TEXT PRIMARY KEY, applied_at BIGINT);",
        ).await.unwrap();
        let manager = SchemaManager::new(&db);
        m20260325_000003_create_channel_module_bindings::Migration
            .up(&manager)
            .await
            .unwrap();
        db.execute_unprepared("INSERT INTO channel_module_bindings(id, channel_id, module_slug, is_enabled, settings) VALUES ('historical', 'web', 'pages', 1, '{}')").await.unwrap();
        assert!(
            Migration.up(&manager).await.is_err(),
            "archive requires the write freeze"
        );
        assert_eq!(
            count(&db, "SELECT COUNT(*) AS count FROM channel_module_bindings")
                .await
                .unwrap(),
            1
        );
        super::super::m20261224_000024_retire_channel_module_bindings::Migration
            .up(&manager)
            .await
            .unwrap();
        Migration.up(&manager).await.unwrap();
        assert!(
            require_archive(&db).await.is_err(),
            "unrecorded migration must not admit startup"
        );
        db.execute_unprepared(&format!(
            "INSERT INTO seaql_migrations VALUES ('{}', 1), ('{}', 1)",
            super::super::MODULE_BINDING_RETIREMENT_MIGRATION,
            super::super::MODULE_BINDING_ARCHIVE_MIGRATION
        ))
        .await
        .unwrap();
        require_archive(&db).await.unwrap();
        assert!(
            db.execute_unprepared("UPDATE retired_channel_module_bindings SET settings='{}'")
                .await
                .is_err()
        );
        assert!(
            db.execute_unprepared("DELETE FROM retired_channel_module_bindings")
                .await
                .is_err()
        );
        assert!(db.execute_unprepared("INSERT INTO retired_channel_module_bindings SELECT * FROM retired_channel_module_bindings").await.is_err());
        db.execute_unprepared("DELETE FROM channels WHERE id='web'")
            .await
            .unwrap();
        assert_eq!(count(&db, "SELECT COUNT(*) AS count FROM retired_channel_module_bindings WHERE id='historical' AND channel_id='web'").await.unwrap(), 1);
        assert!(
            Migration.down(&manager).await.is_err(),
            "orphan history must not be discarded"
        );
        require_archive(&db).await.unwrap();
        db.execute_unprepared("INSERT INTO channels VALUES ('web')")
            .await
            .unwrap();
        Migration.down(&manager).await.unwrap();
        assert!(require_archive(&db).await.is_err());
        assert_eq!(count(&db, "SELECT COUNT(*) AS count FROM channel_module_bindings WHERE id='historical' AND module_slug='pages'").await.unwrap(), 1);
        assert!(
            db.execute_unprepared("UPDATE channel_module_bindings SET is_enabled=0")
                .await
                .is_err()
        );
    }
}
