//! Preserve permanent activation fences and their selection continuity.
use sea_orm::{ConnectionTrait, Statement};
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE FUNCTION module_activation_fence_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP IN ('DELETE', 'TRUNCATE') THEN
        RAISE EXCEPTION 'Artifact activation fence cannot be removed' USING ERRCODE = '23514';
    ELSIF TG_OP = 'INSERT' THEN
        IF NEW.selection_generation IS DISTINCT FROM 0 THEN
            RAISE EXCEPTION 'Artifact selection generation must start at zero' USING ERRCODE = '23514';
        END IF;
    ELSE
        IF NEW.scope_kind IS DISTINCT FROM OLD.scope_kind
           OR NEW.scope_tenant_key IS DISTINCT FROM OLD.scope_tenant_key
           OR NEW.slug IS DISTINCT FROM OLD.slug THEN
            RAISE EXCEPTION 'Artifact activation fence identity is immutable' USING ERRCODE = '23514';
        END IF;
        IF NEW.selection_generation IS DISTINCT FROM OLD.selection_generation THEN
            IF OLD.selection_generation = 9223372036854775807 THEN
                RAISE EXCEPTION 'Artifact selection generation exhausted' USING ERRCODE = '23514';
            END IF;
            IF NEW.selection_generation IS DISTINCT FROM OLD.selection_generation + 1 THEN
                RAISE EXCEPTION 'Artifact selection generation must advance by one' USING ERRCODE = '23514';
            END IF;
        END IF;
    END IF;
    -- Raw UPDATE can already hold the fence row. Never wait for the gate.
    -- Raw INSERT must take it before the unique index can block a registry
    -- trigger attempting to create the same previously absent fence.
    IF NEW.scope_kind = 'platform' THEN
        IF NOT pg_try_advisory_xact_lock(hashtextextended('rustok:module-artifact-platform:' || NEW.slug, 0)) THEN
            RAISE EXCEPTION 'Artifact activation platform fence busy' USING ERRCODE = '55P03';
        END IF;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_activation_fence_guard
BEFORE INSERT OR UPDATE OR DELETE ON module_artifact_activation_locks
FOR EACH ROW EXECUTE FUNCTION module_activation_fence_guard();
CREATE TRIGGER module_activation_fence_no_truncate
BEFORE TRUNCATE ON module_artifact_activation_locks
FOR EACH STATEMENT EXECUTE FUNCTION module_activation_fence_guard();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER module_activation_fence_insert
BEFORE INSERT ON module_artifact_activation_locks
WHEN typeof(NEW.selection_generation) <> 'integer' OR NEW.selection_generation <> 0
 OR EXISTS (SELECT 1 FROM module_artifact_activation_locks
            WHERE (scope_kind = NEW.scope_kind AND scope_tenant_key = NEW.scope_tenant_key AND slug = NEW.slug)
               OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'Artifact activation fence must start at zero and cannot be replaced'); END;
CREATE TRIGGER module_activation_fence_update
BEFORE UPDATE ON module_artifact_activation_locks
WHEN NEW.scope_kind IS NOT OLD.scope_kind OR NEW.scope_tenant_key IS NOT OLD.scope_tenant_key
 OR NEW.slug IS NOT OLD.slug OR NEW.rowid IS NOT OLD.rowid
 OR typeof(OLD.selection_generation) <> 'integer' OR typeof(NEW.selection_generation) <> 'integer'
 OR NOT (NEW.selection_generation = OLD.selection_generation
    OR (OLD.selection_generation < 9223372036854775807
        AND NEW.selection_generation = OLD.selection_generation + 1))
BEGIN SELECT RAISE(ABORT, 'Artifact activation fence identity or generation is invalid'); END;
CREATE TRIGGER module_activation_fence_delete
BEFORE DELETE ON module_artifact_activation_locks
BEGIN SELECT RAISE(ABORT, 'Artifact activation fence cannot be removed'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "LOCK TABLE module_artifact_activation_locks IN SHARE ROW EXCLUSIVE MODE",
                )
                .await?;
                db.execute_unprepared(POSTGRES).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "UPDATE module_artifact_activation_locks SET slug = slug WHERE 1 = 0",
                )
                .await?;
                let invalid = db.query_one_raw(Statement::from_string(
                    sea_orm::DbBackend::Sqlite,
                    "SELECT 1 AS invalid FROM module_artifact_activation_locks
                     WHERE typeof(selection_generation) <> 'integer' OR selection_generation < 0 LIMIT 1",
                )).await?;
                if invalid.is_some() {
                    return Err(DbErr::Migration(
                        "invalid artifact selection generation; offline recovery required".into(),
                    ));
                }
                db.execute_unprepared(SQLITE).await?;
                // Preserve migration 000101's permanent witness semantics.
                // Only fence creation changes: never issue a conflicting INSERT.
                for (event, row, predicate) in [
                    ("INSERT", "NEW", ""),
                    (
                        "UPDATE",
                        "NEW",
                        "WHEN NEW.status IS NOT OLD.status OR NEW.checksum_sha256 IS NOT OLD.checksum_sha256",
                    ),
                    ("DELETE", "OLD", ""),
                ] {
                    db.execute_unprepared(&format!(
                        "DROP TRIGGER registry_release_authority_{event};
                         CREATE TRIGGER registry_release_authority_{event}
                         AFTER {event} ON registry_module_releases {predicate}
                         BEGIN
                           INSERT INTO module_artifact_activation_locks (scope_kind, scope_tenant_key, slug)
                             SELECT 'platform', 'platform', {row}.slug
                             WHERE NOT EXISTS (SELECT 1 FROM module_artifact_activation_locks
                               WHERE scope_kind = 'platform' AND scope_tenant_key = 'platform' AND slug = {row}.slug);
                           SELECT RAISE(ABORT, 'Registry release authority exhausted')
                             WHERE EXISTS (SELECT 1 FROM registry_release_authority_revisions
                               WHERE slug = {row}.slug AND version = {row}.version AND revision = 9223372036854775807);
                           UPDATE registry_release_authority_revisions SET revision = revision + 1
                             WHERE slug = {row}.slug AND version = {row}.version;
                           INSERT INTO registry_release_authority_revisions (slug, version, revision)
                             SELECT {row}.slug, {row}.version, 1
                             WHERE NOT EXISTS (SELECT 1 FROM registry_release_authority_revisions
                               WHERE slug = {row}.slug AND version = {row}.version);
                         END"
                    )).await?;
                }
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "activation fence continuity cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ModuleInstallationScope;
    use sea_orm::{Database, DatabaseConnection, DatabaseTransaction, DbBackend, TransactionTrait};

    const SCHEMA: &str = "CREATE TABLE module_artifact_activation_locks (
        scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL,
        selection_generation BIGINT NOT NULL DEFAULT 0 CHECK (selection_generation >= 0),
        PRIMARY KEY (scope_kind, scope_tenant_key, slug));
        CREATE TABLE registry_module_releases (
            id TEXT PRIMARY KEY, slug TEXT NOT NULL, version TEXT NOT NULL,
            status TEXT NOT NULL, checksum_sha256 TEXT, UNIQUE(slug, version));";
    const RELEASE: &str = "INSERT INTO registry_module_releases VALUES
        ('release', 'sample', '1.0.0', 'active', 'digest')";
    const GENERATION: &str = "SELECT selection_generation FROM module_artifact_activation_locks
        WHERE scope_kind = 'platform' AND scope_tenant_key = 'platform' AND slug = 'sample'";

    async fn setup(manager: &SchemaManager<'_>) {
        manager
            .get_connection()
            .execute_unprepared(SCHEMA)
            .await
            .unwrap();
        super::super::m20261127_000096_registry_release_authority::Migration
            .up(manager)
            .await
            .unwrap();
        super::super::m20261127_000098_registry_platform_lock_order::Migration
            .up(manager)
            .await
            .unwrap();
        super::super::m20261127_000101_registry_authority_witness_integrity::Migration
            .up(manager)
            .await
            .unwrap();
        manager
            .get_connection()
            .execute_unprepared(RELEASE)
            .await
            .unwrap();
        manager
            .get_connection()
            .execute_unprepared(
                "UPDATE module_artifact_activation_locks SET selection_generation = 7",
            )
            .await
            .unwrap();
        Migration.up(manager).await.unwrap();
    }

    async fn generation(db: &impl ConnectionTrait) -> i64 {
        db.query_one_raw(Statement::from_string(
            db.get_database_backend(),
            GENERATION,
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "selection_generation")
        .unwrap()
    }

    const INVALID: &[&str] = &[
        "DELETE FROM module_artifact_activation_locks",
        "UPDATE module_artifact_activation_locks SET selection_generation = 0",
        "UPDATE module_artifact_activation_locks SET selection_generation = 9",
        "UPDATE module_artifact_activation_locks SET slug = 'other'",
        "INSERT INTO module_artifact_activation_locks VALUES ('platform', 'platform', 'other', 4)",
    ];

    #[tokio::test]
    async fn sqlite_fence_generation_survives_raw_writes_and_registry_aba() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        setup(&SchemaManager::new(&db)).await;
        db.execute_unprepared("PRAGMA recursive_triggers = OFF")
            .await
            .unwrap();
        for sql in INVALID.iter().copied().chain([
            "INSERT OR REPLACE INTO module_artifact_activation_locks VALUES ('platform', 'platform', 'sample', 0)",
            "INSERT OR REPLACE INTO module_artifact_activation_locks (rowid, scope_kind, scope_tenant_key, slug, selection_generation)
             SELECT rowid, 'platform', 'platform', 'other', 0 FROM module_artifact_activation_locks",
            "UPDATE module_artifact_activation_locks SET rowid = rowid + 1",
            "UPDATE module_artifact_activation_locks SET selection_generation = 7.5",
        ]) {
            assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
            assert_eq!(generation(&db).await, 7);
        }
        let tx = db.begin().await.unwrap();
        crate::installation::acquire_artifact_activation_lock(
            &tx,
            &ModuleInstallationScope::Platform,
            "sample",
        )
        .await
        .unwrap();
        assert_eq!(generation(&tx).await, 7);
        tx.execute_unprepared("UPDATE registry_module_releases SET status = 'yanked'")
            .await
            .unwrap();
        tx.execute_unprepared("DELETE FROM registry_module_releases")
            .await
            .unwrap();
        tx.execute_unprepared(RELEASE).await.unwrap();
        assert_eq!(generation(&tx).await, 7);
        let row = tx.query_one_raw(Statement::from_string(DbBackend::Sqlite,
            "SELECT revision FROM registry_release_authority_revisions WHERE slug = 'sample' AND version = '1.0.0'"))
            .await.unwrap().unwrap();
        assert_eq!(row.try_get::<i64>("", "revision").unwrap(), 4);
        tx.execute_unprepared(
            "UPDATE module_artifact_activation_locks SET selection_generation = 8",
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(generation(&db).await, 8);
    }

    async fn transaction(db: &DatabaseConnection, schema: &str) -> DatabaseTransaction {
        let tx = crate::backend::begin_fenced_transaction(db).await.unwrap();
        tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        tx
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_raw_fence_birth_shares_registry_gate_and_preserves_generation() {
        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("activation_fence_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let setup_tx = transaction(&db, &schema).await;
        setup(&SchemaManager::new(&setup_tx)).await;
        setup_tx.commit().await.unwrap();
        for sql in INVALID
            .iter()
            .copied()
            .chain(["TRUNCATE module_artifact_activation_locks"])
        {
            let tx = transaction(&db, &schema).await;
            assert!(tx.execute_unprepared(sql).await.is_err(), "{sql}");
            tx.rollback().await.unwrap();
        }

        let holder = transaction(&db, &schema).await;
        holder
            .execute_unprepared(
                "INSERT INTO module_artifact_activation_locks
            (scope_kind, scope_tenant_key, slug) VALUES ('platform', 'platform', 'new_slug')",
            )
            .await
            .unwrap();
        let writer = transaction(&db, &schema).await;
        let error = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            writer.execute_unprepared(
                "INSERT INTO registry_module_releases VALUES
                ('new-release', 'new_slug', '1.0.0', 'active', 'digest')",
            ),
        )
        .await
        .expect("registry must not wait on a raw first fence insertion")
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Registry release platform fence busy"),
            "{error}"
        );
        writer.rollback().await.unwrap();
        holder.rollback().await.unwrap();

        let tx = transaction(&db, &schema).await;
        assert_eq!(generation(&tx).await, 7);
        crate::installation::acquire_artifact_activation_lock(
            &tx,
            &ModuleInstallationScope::Platform,
            "sample",
        )
        .await
        .unwrap();
        assert_eq!(generation(&tx).await, 7);
        tx.execute_unprepared(
            "UPDATE module_artifact_activation_locks SET selection_generation = 8",
        )
        .await
        .unwrap();
        tx.execute_unprepared("UPDATE registry_module_releases SET status = 'yanked'")
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let check = transaction(&db, &schema).await;
        assert_eq!(generation(&check).await, 8);
        check.rollback().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
