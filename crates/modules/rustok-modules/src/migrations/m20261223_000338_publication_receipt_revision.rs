use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

/// Bind a publication receipt to the exact reviewed aggregate revision. Old
/// receipts cannot reconstruct that revision from mutable aggregate state;
/// preserve their audit evidence, but do not allow them to authorize replay.
#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => &[
                "ALTER TABLE registry_publication_operations ADD COLUMN expected_revision BIGINT",
                "ALTER TABLE registry_publication_operations ADD CONSTRAINT registry_publication_receipt_revision_valid CHECK (expected_revision IS NOT NULL AND expected_revision > 0 AND expected_revision < 9223372036854775807) NOT VALID",
                "CREATE FUNCTION registry_publication_receipt_revision_immutable() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.expected_revision IS DISTINCT FROM OLD.expected_revision THEN RAISE EXCEPTION 'publication receipt revision is immutable'; END IF; RETURN NEW; END; $$",
                "CREATE TRIGGER registry_publication_receipt_revision_immutable BEFORE UPDATE OF expected_revision ON registry_publication_operations FOR EACH ROW EXECUTE FUNCTION registry_publication_receipt_revision_immutable()",
            ][..],
            SupportedBackend::Sqlite => &[
                "ALTER TABLE registry_publication_operations ADD COLUMN expected_revision INTEGER CHECK (expected_revision IS NULL OR (typeof(expected_revision) = 'integer' AND expected_revision > 0 AND expected_revision < 9223372036854775807))",
                "CREATE TRIGGER registry_publication_receipt_revision_required BEFORE INSERT ON registry_publication_operations WHEN NEW.expected_revision IS NULL BEGIN SELECT RAISE(ABORT, 'publication receipt requires reviewed revision'); END",
                "CREATE TRIGGER registry_publication_receipt_revision_immutable BEFORE UPDATE OF expected_revision ON registry_publication_operations WHEN NEW.expected_revision IS NOT OLD.expected_revision BEGIN SELECT RAISE(ABORT, 'publication receipt revision is immutable'); END",
            ][..],
        };
        for statement in sql {
            manager
                .get_connection()
                .execute_unprepared(statement)
                .await?;
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "publication receipt revision cannot be discarded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, DbBackend, Statement};

    #[tokio::test]
    async fn sqlite_publication_receipt_requires_positive_exact_revision_without_guessing_legacy() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE registry_publication_operations (operation_id TEXT PRIMARY KEY); INSERT INTO registry_publication_operations VALUES ('legacy')").await.unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        let row = db.query_one_raw(Statement::from_string(DbBackend::Sqlite, "SELECT expected_revision FROM registry_publication_operations WHERE operation_id='legacy'".to_string())).await.unwrap().unwrap();
        assert!(
            row.try_get::<Option<i64>>("", "expected_revision")
                .unwrap()
                .is_none()
        );
        for invalid in ["NULL", "0", "-1", "9223372036854775807", "1.5"] {
            assert!(
                db.execute_unprepared(&format!(
                    "INSERT INTO registry_publication_operations VALUES ('invalid', {invalid})"
                ))
                .await
                .is_err()
            );
        }
        db.execute_unprepared("INSERT INTO registry_publication_operations VALUES ('new', 7)")
            .await
            .unwrap();
        assert!(db.execute_unprepared("UPDATE registry_publication_operations SET expected_revision=8 WHERE operation_id='new'").await.is_err());
        assert!(db.execute_unprepared("UPDATE registry_publication_operations SET expected_revision=7 WHERE operation_id='legacy'").await.is_err());
    }

    #[tokio::test]
    #[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
    async fn postgres_publication_receipt_preserves_legacy_and_fences_new_revision() {
        let mut options = sea_orm::ConnectOptions::new(
            std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap(),
        );
        options.max_connections(1).min_connections(1);
        let db = Database::connect(options).await.unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("publication_receipt_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}; SET search_path TO {schema}; CREATE TABLE registry_publication_operations (operation_id TEXT PRIMARY KEY); INSERT INTO registry_publication_operations VALUES ('legacy')")).await.unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        let row = db.query_one_raw(Statement::from_string(DbBackend::Postgres, "SELECT expected_revision FROM registry_publication_operations WHERE operation_id='legacy'".to_string())).await.unwrap().unwrap();
        assert!(
            row.try_get::<Option<i64>>("", "expected_revision")
                .unwrap()
                .is_none()
        );
        for invalid in ["NULL", "0", "-1", "9223372036854775807"] {
            assert!(
                db.execute_unprepared(&format!(
                    "INSERT INTO registry_publication_operations VALUES ('invalid', {invalid})"
                ))
                .await
                .is_err()
            );
        }
        db.execute_unprepared("INSERT INTO registry_publication_operations VALUES ('new', 7)")
            .await
            .unwrap();
        assert!(db.execute_unprepared("UPDATE registry_publication_operations SET expected_revision=8 WHERE operation_id='new'").await.is_err());
        assert!(db.execute_unprepared("UPDATE registry_publication_operations SET expected_revision=7 WHERE operation_id='legacy'").await.is_err());
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
