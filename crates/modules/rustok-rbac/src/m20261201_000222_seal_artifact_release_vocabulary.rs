//! Seal the complete inert permission vocabulary of an admitted release.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

// The digest is the permanent identity, including for an empty vocabulary.
// Existing rows are not backfilled as admission evidence: only trusted
// manifest re-admission may attest the complete set.
const POSTGRES: &str = r#"
LOCK TABLE rbac_artifact_release_permission_definitions IN SHARE ROW EXCLUSIVE MODE;
CREATE TABLE rbac_artifact_release_permission_admissions (
    release_digest TEXT PRIMARY KEY CHECK (release_digest <> '' AND btrim(release_digest) = release_digest),
    module_slug TEXT NOT NULL CHECK (module_slug <> '' AND btrim(module_slug) = module_slug),
    permission_keys TEXT NOT NULL
);
CREATE FUNCTION rbac_try_release_permission_admission(release_key TEXT)
RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
    LOCK TABLE rbac_artifact_release_permission_definitions IN ROW EXCLUSIVE MODE NOWAIT;
    LOCK TABLE rbac_artifact_release_permission_admissions IN ROW EXCLUSIVE MODE NOWAIT;
    IF current_setting('transaction_isolation') <> 'read committed'
        OR row_security_active('rbac_artifact_release_permission_definitions'::regclass)
        OR row_security_active('rbac_artifact_release_permission_admissions'::regclass) THEN
        RAISE EXCEPTION 'RBAC release admission requires current complete visibility' USING ERRCODE = '42501';
    END IF;
    IF NOT pg_try_advisory_xact_lock(hashtextextended(
        'rustok:rbac-release-permissions:' || release_key, 0)) THEN
        RAISE EXCEPTION 'RBAC release admission busy' USING ERRCODE = '55P03';
    END IF;
    RETURN true;
END $$;
CREATE FUNCTION rbac_guard_release_permission_definition() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE release_key TEXT;
BEGIN
    IF TG_OP = 'UPDATE' OR TG_OP = 'TRUNCATE' THEN
        RAISE EXCEPTION 'RBAC release permission definitions are immutable' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'DELETE' THEN release_key := OLD.release_digest;
    ELSE release_key := NEW.release_digest; END IF;
    PERFORM rbac_try_release_permission_admission(release_key);
    IF EXISTS (SELECT 1 FROM rbac_artifact_release_permission_admissions
        WHERE release_digest = release_key) THEN
        RAISE EXCEPTION 'RBAC release permission vocabulary is sealed' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER rbac_release_permission_seal_guard
BEFORE INSERT OR UPDATE OR DELETE ON rbac_artifact_release_permission_definitions
FOR EACH ROW EXECUTE FUNCTION rbac_guard_release_permission_definition();
CREATE TRIGGER rbac_release_permission_no_truncate
BEFORE TRUNCATE ON rbac_artifact_release_permission_definitions
FOR EACH STATEMENT EXECUTE FUNCTION rbac_guard_release_permission_definition();
CREATE FUNCTION rbac_guard_release_permission_admission() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'RBAC release permission admission is permanent' USING ERRCODE = '23514';
    END IF;
    PERFORM rbac_try_release_permission_admission(NEW.release_digest);
    IF jsonb_typeof(NEW.permission_keys::jsonb) IS DISTINCT FROM 'array' THEN
        RAISE EXCEPTION 'RBAC release admission requires a key array' USING ERRCODE = '23514';
    END IF;
    IF EXISTS (SELECT 1 FROM jsonb_array_elements(NEW.permission_keys::jsonb) AS k(value)
        WHERE jsonb_typeof(k.value) <> 'string')
        OR jsonb_array_length(NEW.permission_keys::jsonb) <> (
            SELECT count(*) FROM rbac_artifact_release_permission_definitions
            WHERE release_digest = NEW.release_digest)
        OR EXISTS (
            SELECT 1 FROM rbac_artifact_release_permission_definitions d
            WHERE d.release_digest = NEW.release_digest AND (
                d.module_slug COLLATE "C" <> NEW.module_slug COLLATE "C"
                OR left(d.permission_key, length(NEW.module_slug) + 1) COLLATE "C" <> (NEW.module_slug || '.') COLLATE "C"
                OR length(d.permission_key) <= length(NEW.module_slug) + 1
                OR NOT EXISTS (SELECT 1 FROM jsonb_array_elements_text(NEW.permission_keys::jsonb) AS k(value)
                    WHERE k.value COLLATE "C" = d.permission_key COLLATE "C")))
    THEN
        RAISE EXCEPTION 'RBAC release admission does not match definitions' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER rbac_release_permission_admission_guard
BEFORE INSERT OR UPDATE OR DELETE ON rbac_artifact_release_permission_admissions
FOR EACH ROW EXECUTE FUNCTION rbac_guard_release_permission_admission();
CREATE TRIGGER rbac_release_permission_admission_no_truncate
BEFORE TRUNCATE ON rbac_artifact_release_permission_admissions
FOR EACH STATEMENT EXECUTE FUNCTION rbac_guard_release_permission_admission();
"#;

// WITHOUT ROWID and explicit collision checks also cover SQLite REPLACE
// with recursive_triggers disabled; a sealed definition cannot be displaced
// through an unrelated release's primary key or hidden rowid.
const SQLITE: &str = r#"
CREATE TABLE rbac_artifact_release_permission_admissions (
    release_digest TEXT NOT NULL PRIMARY KEY CHECK (release_digest <> '' AND trim(release_digest) = release_digest),
    module_slug TEXT NOT NULL CHECK (module_slug <> '' AND trim(module_slug) = module_slug),
    permission_keys TEXT NOT NULL
) WITHOUT ROWID;
CREATE TRIGGER rbac_release_permission_admission_insert_guard
BEFORE INSERT ON rbac_artifact_release_permission_admissions
BEGIN
    SELECT CASE WHEN typeof(NEW.release_digest) <> 'text'
        OR typeof(NEW.module_slug) <> 'text'
        OR typeof(NEW.permission_keys) <> 'text'
        OR EXISTS (SELECT 1 FROM rbac_artifact_release_permission_admissions WHERE release_digest = NEW.release_digest)
        OR json_valid(NEW.permission_keys) <> 1
        THEN RAISE(ABORT, 'RBAC release admission invalid or already sealed') END;
    SELECT CASE WHEN json_type(NEW.permission_keys) <> 'array'
        THEN RAISE(ABORT, 'RBAC release admission requires a key array') END;
    SELECT CASE WHEN EXISTS (SELECT 1 FROM json_each(NEW.permission_keys) WHERE type <> 'text')
        OR json_array_length(NEW.permission_keys) <> (
            SELECT count(*) FROM rbac_artifact_release_permission_definitions WHERE release_digest = NEW.release_digest)
        OR EXISTS (
            SELECT 1 FROM rbac_artifact_release_permission_definitions d
            WHERE d.release_digest = NEW.release_digest AND (
                d.module_slug COLLATE BINARY <> NEW.module_slug COLLATE BINARY
                OR substr(d.permission_key, 1, length(NEW.module_slug) + 1) COLLATE BINARY <> (NEW.module_slug || '.') COLLATE BINARY
                OR length(d.permission_key) <= length(NEW.module_slug) + 1
                OR NOT EXISTS (SELECT 1 FROM json_each(NEW.permission_keys) k
                    WHERE k.value COLLATE BINARY = d.permission_key COLLATE BINARY)))
        THEN RAISE(ABORT, 'RBAC release admission does not match definitions') END;
END;
CREATE TRIGGER rbac_release_permission_admission_no_update
BEFORE UPDATE ON rbac_artifact_release_permission_admissions
BEGIN SELECT RAISE(ABORT, 'RBAC release permission admission is permanent'); END;
CREATE TRIGGER rbac_release_permission_admission_no_delete
BEFORE DELETE ON rbac_artifact_release_permission_admissions
BEGIN SELECT RAISE(ABORT, 'RBAC release permission admission is permanent'); END;
CREATE TRIGGER rbac_release_permission_seal_insert_guard
BEFORE INSERT ON rbac_artifact_release_permission_definitions
WHEN typeof(NEW.release_digest) <> 'text'
 OR EXISTS (SELECT 1 FROM rbac_artifact_release_permission_admissions WHERE release_digest = NEW.release_digest)
 OR EXISTS (
    SELECT 1 FROM rbac_artifact_release_permission_definitions d
    JOIN rbac_artifact_release_permission_admissions a ON a.release_digest = d.release_digest
    WHERE d.id = NEW.id OR d.rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'RBAC release permission vocabulary is sealed'); END;
CREATE TRIGGER rbac_release_permission_seal_delete_guard
BEFORE DELETE ON rbac_artifact_release_permission_definitions
WHEN EXISTS (SELECT 1 FROM rbac_artifact_release_permission_admissions WHERE release_digest = OLD.release_digest)
BEGIN SELECT RAISE(ABORT, 'RBAC release permission vocabulary is sealed'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(POSTGRES).await?;
            }
            DatabaseBackend::Sqlite => {
                db.execute_unprepared(SQLITE).await?;
            }
            _ => {
                return Err(DbErr::Migration(
                    "unsupported release permission admission backend".into(),
                ));
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "release permission admission seals cannot be discarded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::{
        Database, DatabaseConnection, DatabaseTransaction, TransactionTrait,
    };

    #[tokio::test]
    #[ignore = "requires RUSTOK_RBAC_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_release_seal_fences_competing_writers_and_raw_dml() {
        async fn tx(db: &DatabaseConnection, schema: &str) -> DatabaseTransaction {
            let tx = db.begin().await.unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .unwrap();
            tx
        }
        let db = Database::connect(std::env::var("RUSTOK_RBAC_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let schema = format!("rbac_release_seal_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let setup = tx(&db, &schema).await;
        setup
            .execute_unprepared(
                "CREATE TABLE rbac_artifact_release_permission_definitions (
                id UUID PRIMARY KEY, release_digest TEXT NOT NULL, module_slug TEXT NOT NULL,
                permission_key TEXT NOT NULL, UNIQUE(release_digest, permission_key))",
            )
            .await
            .unwrap();
        Migration.up(&SchemaManager::new(&setup)).await.unwrap();
        setup.commit().await.unwrap();

        let first = tx(&db, &schema).await;
        first
            .execute_unprepared("SELECT rbac_try_release_permission_admission('one')")
            .await
            .unwrap();
        first
            .execute_unprepared(
                "INSERT INTO rbac_artifact_release_permission_admissions VALUES ('one','mod','[]')",
            )
            .await
            .unwrap();
        let second = tx(&db, &schema).await;
        let error = tokio::time::timeout(std::time::Duration::from_secs(3),
            second.execute_unprepared(
                "INSERT INTO rbac_artifact_release_permission_admissions VALUES ('one','other','[]')"
            )
        ).await.expect("same-release contention must not wait").unwrap_err();
        assert!(error.to_string().contains("RBAC release admission busy"));
        second.rollback().await.unwrap();
        let independent = tx(&db, &schema).await;
        independent
            .execute_unprepared(
                "INSERT INTO rbac_artifact_release_permission_admissions VALUES ('two','mod','[]')",
            )
            .await
            .unwrap();
        independent.commit().await.unwrap();
        first.commit().await.unwrap();

        for sql in [
            "INSERT INTO rbac_artifact_release_permission_definitions VALUES ('00000000-0000-0000-0000-000000000001','one','mod','mod.new')",
            "UPDATE rbac_artifact_release_permission_admissions SET module_slug = 'other' WHERE release_digest = 'one'",
            "DELETE FROM rbac_artifact_release_permission_admissions WHERE release_digest = 'one'",
            "TRUNCATE rbac_artifact_release_permission_admissions",
            "TRUNCATE rbac_artifact_release_permission_definitions",
        ] {
            let transaction = tx(&db, &schema).await;
            assert!(transaction.execute_unprepared(sql).await.is_err(), "{sql}");
            transaction.rollback().await.unwrap();
        }
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
