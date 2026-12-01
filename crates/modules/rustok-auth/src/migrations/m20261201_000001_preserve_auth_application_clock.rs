//! Preserve both committed application-clock high-water marks.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE FUNCTION auth_guard_application_clock() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'UPDATE' THEN
        RAISE EXCEPTION 'Auth application clock singleton is permanent' USING ERRCODE = '23514';
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id OR NEW.id <> 1
       OR OLD.host_ms < 0 OR OLD.database_ms < 0
       OR NEW.host_ms < OLD.host_ms OR NEW.database_ms < OLD.database_ms THEN
        RAISE EXCEPTION 'Auth application clock floors cannot regress' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER auth_application_clock_guard
BEFORE INSERT OR UPDATE OR DELETE ON auth_application_clock
FOR EACH ROW EXECUTE FUNCTION auth_guard_application_clock();
CREATE TRIGGER auth_application_clock_no_truncate
BEFORE TRUNCATE ON auth_application_clock
FOR EACH STATEMENT EXECUTE FUNCTION auth_guard_application_clock();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER auth_application_clock_no_insert
BEFORE INSERT ON auth_application_clock
BEGIN SELECT RAISE(ABORT, 'Auth application clock singleton is permanent'); END;
CREATE TRIGGER auth_application_clock_no_delete
BEFORE DELETE ON auth_application_clock
BEGIN SELECT RAISE(ABORT, 'Auth application clock singleton is permanent'); END;
CREATE TRIGGER auth_application_clock_guard
BEFORE UPDATE ON auth_application_clock
WHEN NEW.id IS NOT OLD.id OR NEW.id <> 1
 OR typeof(OLD.host_ms) <> 'integer' OR typeof(OLD.database_ms) <> 'integer'
 OR typeof(NEW.host_ms) <> 'integer' OR typeof(NEW.database_ms) <> 'integer'
 OR OLD.host_ms < 0 OR OLD.database_ms < 0
 OR NEW.host_ms < OLD.host_ms OR NEW.database_ms < OLD.database_ms
BEGIN SELECT RAISE(ABORT, 'Auth application clock floors cannot regress'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        let (integer_guard, guards) = match backend {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(
                    "LOCK TABLE auth_application_clock IN SHARE ROW EXCLUSIVE MODE",
                )
                .await?;
                ("", POSTGRES)
            }
            DatabaseBackend::Sqlite => {
                // Reserve the writer before validating the existing singleton.
                db.execute_unprepared(
                    "UPDATE auth_application_clock SET host_ms = host_ms WHERE id = 1",
                )
                .await?;
                (
                    " AND typeof(host_ms) = 'integer' AND typeof(database_ms) = 'integer'",
                    SQLITE,
                )
            }
            _ => {
                return Err(DbErr::Migration(
                    "unsupported Auth application clock backend".into(),
                ));
            }
        };
        let row = db.query_one_raw(Statement::from_string(
            backend,
            format!("SELECT COUNT(*) AS total,
                COUNT(CASE WHEN id = 1 AND host_ms >= 0 AND database_ms >= 0{integer_guard} THEN 1 END) AS valid
                FROM auth_application_clock"),
        )).await?.ok_or_else(|| DbErr::Migration("Auth application clock validation unavailable".into()))?;
        if row.try_get::<i64>("", "total")? != 1 || row.try_get::<i64>("", "valid")? != 1 {
            return Err(DbErr::Migration(
                "invalid Auth application clock; offline recovery required".into(),
            ));
        }
        db.execute_unprepared(guards).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Auth application clock continuity cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::{
        Database, DatabaseConnection, DatabaseTransaction, TransactionTrait,
    };

    async fn setup(manager: &SchemaManager<'_>) {
        super::super::m20261126_000062_create_auth_application_clock::Migration
            .up(manager)
            .await
            .unwrap();
        manager
            .get_connection()
            .execute_unprepared(
                "UPDATE auth_application_clock SET host_ms = 100, database_ms = 200 WHERE id = 1",
            )
            .await
            .unwrap();
        Migration.up(manager).await.unwrap();
    }

    async fn floors(db: &impl ConnectionTrait) -> (i64, i64) {
        let row = db
            .query_one_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT host_ms, database_ms FROM auth_application_clock WHERE id = 1",
            ))
            .await
            .unwrap()
            .unwrap();
        (
            row.try_get("", "host_ms").unwrap(),
            row.try_get("", "database_ms").unwrap(),
        )
    }

    const INVALID: &[&str] = &[
        "DELETE FROM auth_application_clock",
        "INSERT INTO auth_application_clock VALUES (1, 0, 0)",
        "UPDATE auth_application_clock SET host_ms = 0",
        "UPDATE auth_application_clock SET database_ms = 0",
        "UPDATE auth_application_clock SET host_ms = 99, database_ms = 201",
        "UPDATE auth_application_clock SET host_ms = 101, database_ms = 199",
        "UPDATE auth_application_clock SET id = 2",
    ];

    #[tokio::test]
    async fn sqlite_application_clock_floors_are_permanent_and_independently_monotonic() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tx = db.begin().await.unwrap();
        setup(&SchemaManager::new(&tx)).await;
        tx.commit().await.unwrap();
        db.execute_unprepared("PRAGMA recursive_triggers = OFF")
            .await
            .unwrap();
        for sql in INVALID.iter().copied().chain([
            "INSERT OR REPLACE INTO auth_application_clock VALUES (1, 0, 0)",
            "INSERT OR IGNORE INTO auth_application_clock VALUES (1, 0, 0)",
            "UPDATE auth_application_clock SET rowid = 2",
            "UPDATE auth_application_clock SET host_ms = 100.5",
        ]) {
            assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
            assert_eq!(floors(&db).await, (100, 200));
        }

        let tx = db.begin().await.unwrap();
        tx.execute_unprepared("UPDATE auth_application_clock SET host_ms = host_ms WHERE id = 1")
            .await
            .unwrap();
        tx.execute_unprepared("UPDATE auth_application_clock SET host_ms = 101")
            .await
            .unwrap();
        assert_eq!(floors(&tx).await, (101, 200));
        tx.rollback().await.unwrap();
        assert_eq!(floors(&db).await, (100, 200));

        db.execute_unprepared("UPDATE auth_application_clock SET database_ms = 201")
            .await
            .unwrap();
        assert_eq!(floors(&db).await, (100, 201));
        // The existing owner admission writer remains compatible with the guard.
        let sample =
            crate::application_clock::admit_with_clock(&db, &crate::jwt_clock::ClockGuard::new())
                .await
                .unwrap();
        let (host, database) = floors(&db).await;
        assert_eq!(host, sample.timestamp_millis());
        assert!(host >= 100 && database >= 201);
    }

    #[tokio::test]
    async fn sqlite_missing_floor_is_not_reseeded_at_upgrade() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        super::super::m20261126_000062_create_auth_application_clock::Migration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        db.execute_unprepared("DELETE FROM auth_application_clock")
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        assert!(Migration.up(&SchemaManager::new(&tx)).await.is_err());
        tx.rollback().await.unwrap();
        let row = db
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT COUNT(*) AS total FROM auth_application_clock",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "total").unwrap(), 0);
    }

    async fn transaction(db: &DatabaseConnection, schema: &str) -> DatabaseTransaction {
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        tx
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_application_clock_rejects_reset_and_keeps_committed_floors() {
        let db = Database::connect(std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DatabaseBackend::Postgres);
        let schema = format!("auth_clock_integrity_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let tx = transaction(&db, &schema).await;
        setup(&SchemaManager::new(&tx)).await;
        assert_eq!(floors(&tx).await, (100, 200));
        tx.commit().await.unwrap();

        for sql in INVALID
            .iter()
            .copied()
            .chain(["TRUNCATE auth_application_clock"])
        {
            let tx = transaction(&db, &schema).await;
            assert!(tx.execute_unprepared(sql).await.is_err(), "{sql}");
            tx.rollback().await.unwrap();
        }
        let tx = transaction(&db, &schema).await;
        assert_eq!(floors(&tx).await, (100, 200));
        tx.execute_unprepared("UPDATE auth_application_clock SET host_ms = host_ms")
            .await
            .unwrap();
        tx.execute_unprepared("UPDATE auth_application_clock SET host_ms = 101, database_ms = 201")
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let tx = transaction(&db, &schema).await;
        assert_eq!(floors(&tx).await, (101, 201));
        tx.execute_unprepared("UPDATE auth_application_clock SET database_ms = 202")
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        let tx = transaction(&db, &schema).await;
        assert_eq!(floors(&tx).await, (101, 201));
        tx.rollback().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
