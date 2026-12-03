//! Require successful permanent fence/witness writes before a registry release change can commit.
use sea_orm::{ConnectionTrait, Statement};
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE OR REPLACE FUNCTION registry_release_guard_platform_fence() RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE target_slug TEXT;
BEGIN
    IF TG_OP = 'TRUNCATE' THEN
        RAISE EXCEPTION 'Registry releases cannot be truncated' USING ERRCODE = '0A000';
    END IF;
    IF TG_OP = 'UPDATE' THEN
        IF NEW.slug IS DISTINCT FROM OLD.slug OR NEW.version IS DISTINCT FROM OLD.version
           OR NEW.id IS DISTINCT FROM OLD.id THEN
            RAISE EXCEPTION 'Registry release identity is immutable' USING ERRCODE = '23514';
        END IF;
    END IF;
    IF TG_OP = 'DELETE' THEN target_slug := OLD.slug;
    ELSE target_slug := NEW.slug; END IF;
    IF NOT pg_try_advisory_xact_lock(hashtextextended('rustok:module-artifact-platform:' || target_slug, 0)) THEN
        RAISE EXCEPTION 'Registry release platform fence busy' USING ERRCODE = '55P03';
    END IF;
    -- Row-level NOWAIT alone does not cover the implicit table locks.
    -- ROW EXCLUSIVE covers both the lookup and a possible first insertion.
    LOCK TABLE module_artifact_activation_locks IN ROW EXCLUSIVE MODE NOWAIT;
    IF row_security_active('module_artifact_activation_locks'::regclass) THEN
        RAISE EXCEPTION 'Registry release platform fence visibility incomplete' USING ERRCODE = '42501';
    END IF;
    PERFORM 1 FROM module_artifact_activation_locks
      WHERE scope_kind = 'platform' AND scope_tenant_key = 'platform' AND slug = target_slug
      FOR UPDATE NOWAIT;
    IF NOT FOUND THEN
        INSERT INTO module_artifact_activation_locks (scope_kind, scope_tenant_key, slug)
          VALUES ('platform', 'platform', target_slug);
        IF NOT FOUND THEN
            RAISE EXCEPTION 'Registry release platform fence insertion failed' USING ERRCODE = '23514';
        END IF;
    END IF;
    IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
EXCEPTION WHEN lock_not_available THEN
    RAISE EXCEPTION 'Registry release platform fence busy' USING ERRCODE = '55P03';
END $$;

CREATE OR REPLACE FUNCTION registry_release_advance_authority() RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE target_slug TEXT; target_version TEXT; current_revision BIGINT;
        expected_revision BIGINT; applied_revision BIGINT;
BEGIN
    IF TG_OP = 'UPDATE' THEN
        IF NEW.status IS NOT DISTINCT FROM OLD.status AND
           NEW.checksum_sha256 IS NOT DISTINCT FROM OLD.checksum_sha256 THEN
            RETURN NEW;
        END IF;
    END IF;
    IF TG_OP = 'DELETE' THEN
        target_slug := OLD.slug; target_version := OLD.version;
    ELSE
        target_slug := NEW.slug; target_version := NEW.version;
    END IF;
    -- The earlier slug gate is held by the release BEFORE trigger.
    -- A maintenance reader may independently hold a witness row or table.
    -- Reject rather than wait while holding a release row.
    LOCK TABLE registry_release_authority_revisions IN ROW EXCLUSIVE MODE NOWAIT;
    IF row_security_active('registry_release_authority_revisions'::regclass) THEN
        RAISE EXCEPTION 'Registry release authority witness visibility incomplete' USING ERRCODE = '42501';
    END IF;
    SELECT revision INTO current_revision FROM registry_release_authority_revisions
      WHERE slug = target_slug AND version = target_version FOR UPDATE NOWAIT;
    IF FOUND THEN
        IF current_revision = 9223372036854775807 THEN
            RAISE EXCEPTION 'Registry release authority exhausted' USING ERRCODE = '23514';
        END IF;
        expected_revision := current_revision + 1;
        UPDATE registry_release_authority_revisions SET revision = expected_revision
          WHERE slug = target_slug AND version = target_version
          RETURNING revision INTO applied_revision;
    ELSE
        expected_revision := 1;
        INSERT INTO registry_release_authority_revisions (slug, version, revision)
          VALUES (target_slug, target_version, expected_revision)
          RETURNING revision INTO applied_revision;
    END IF;
    IF NOT FOUND OR applied_revision IS DISTINCT FROM expected_revision THEN
        RAISE EXCEPTION 'Registry release authority witness write failed' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
EXCEPTION WHEN lock_not_available THEN
    RAISE EXCEPTION 'Registry release authority witness busy' USING ERRCODE = '55P03';
END $$;
"#;

async fn install_sqlite(db: &impl ConnectionTrait) -> Result<(), DbErr> {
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
               SELECT RAISE(ABORT, 'Registry release platform fence insertion failed')
                 WHERE NOT EXISTS (SELECT 1 FROM module_artifact_activation_locks
                   WHERE scope_kind = 'platform' AND scope_tenant_key = 'platform' AND slug = {row}.slug);
               SELECT RAISE(ABORT, 'Registry release authority exhausted')
                 WHERE EXISTS (SELECT 1 FROM registry_release_authority_revisions
                   WHERE slug = {row}.slug AND version = {row}.version AND revision = 9223372036854775807);
               UPDATE registry_release_authority_revisions SET revision = revision + 1
                 WHERE slug = {row}.slug AND version = {row}.version;
               SELECT RAISE(ABORT, 'Registry release authority witness write failed')
                 WHERE changes() <> 1 AND EXISTS (SELECT 1 FROM registry_release_authority_revisions
                   WHERE slug = {row}.slug AND version = {row}.version);
               INSERT INTO registry_release_authority_revisions (slug, version, revision)
                 SELECT {row}.slug, {row}.version, 1
                 WHERE NOT EXISTS (SELECT 1 FROM registry_release_authority_revisions
                   WHERE slug = {row}.slug AND version = {row}.version);
               SELECT RAISE(ABORT, 'Registry release authority witness write failed')
                 WHERE NOT EXISTS (SELECT 1 FROM registry_release_authority_revisions
                   WHERE slug = {row}.slug AND version = {row}.version
                     AND typeof(revision) = 'integer' AND revision >= 1);
             END"
        )).await?;
    }
    Ok(())
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        let storage_guard = match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "LOCK TABLE registry_module_releases, registry_release_authority_revisions IN SHARE ROW EXCLUSIVE MODE NOWAIT"
                ).await?;
                db.execute_unprepared(
                    "DO $$ BEGIN
                        IF row_security_active('registry_module_releases'::regclass)
                           OR row_security_active('registry_release_authority_revisions'::regclass) THEN
                            RAISE EXCEPTION 'Registry witness baseline visibility incomplete' USING ERRCODE = '42501';
                        END IF;
                    END $$"
                ).await?;
                ""
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "UPDATE registry_module_releases SET status = status WHERE 1 = 0",
                )
                .await?;
                " AND typeof(w.revision) = 'integer'"
            }
        };
        let invalid = db.query_one_raw(Statement::from_string(
            backend.db_backend(),
            format!("SELECT 1 AS invalid FROM registry_module_releases r
                     WHERE NOT EXISTS (SELECT 1 FROM registry_release_authority_revisions w
                       WHERE w.slug = r.slug AND w.version = r.version AND w.revision >= 1{storage_guard})
                     LIMIT 1"),
        )).await?;
        if invalid.is_some() {
            return Err(DbErr::Migration(
                "registry release witness missing or invalid; offline recovery required".into(),
            ));
        }
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(POSTGRES).await?;
            }
            SupportedBackend::Sqlite => install_sqlite(db).await?,
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "registry witness effect integrity cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, DatabaseConnection, DatabaseTransaction, DbBackend, TransactionTrait};

    const EXISTING: &str =
        "INSERT INTO registry_module_releases VALUES ('r', 'sample', '1.0.0', 'active', 'digest')";
    const FRESH: &str =
        "INSERT INTO registry_module_releases VALUES ('n', 'fresh', '1.0.0', 'active', 'digest')";
    const SUPPRESSED: &[(&str, &str, &str)] = &[
        (
            "registry_release_authority_revisions",
            "UPDATE",
            "UPDATE registry_module_releases SET status = 'yanked'",
        ),
        (
            "registry_release_authority_revisions",
            "UPDATE",
            "DELETE FROM registry_module_releases",
        ),
        ("registry_release_authority_revisions", "INSERT", FRESH),
        ("module_artifact_activation_locks", "INSERT", FRESH),
    ];

    async fn setup(manager: &SchemaManager<'_>) {
        let db = manager.get_connection();
        db.execute_unprepared(
            "CREATE TABLE module_artifact_activation_locks (
                scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL,
                selection_generation BIGINT NOT NULL DEFAULT 0,
                PRIMARY KEY (scope_kind, scope_tenant_key, slug));
             CREATE TABLE registry_module_releases (
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, version TEXT NOT NULL,
                status TEXT NOT NULL, checksum_sha256 TEXT, UNIQUE(slug, version))",
        )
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
        super::super::m20261128_000107_activation_fence_integrity::Migration
            .up(manager)
            .await
            .unwrap();
        db.execute_unprepared(EXISTING).await.unwrap();
    }

    async fn count(db: &impl ConnectionTrait, sql: &str) -> i64 {
        db.query_one_raw(Statement::from_string(
            db.get_database_backend(),
            sql.to_owned(),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "value")
        .unwrap()
    }

    async fn assert_original(db: &impl ConnectionTrait) {
        assert_eq!(count(db, "SELECT COUNT(*) AS value FROM registry_module_releases WHERE status = 'active' AND id = 'r'").await, 1);
        assert_eq!(
            count(db, "SELECT COUNT(*) AS value FROM registry_module_releases").await,
            1
        );
        assert_eq!(count(db, "SELECT revision AS value FROM registry_release_authority_revisions WHERE slug = 'sample'").await, 1);
        assert_eq!(
            count(
                db,
                "SELECT COUNT(*) AS value FROM registry_release_authority_revisions"
            )
            .await,
            1
        );
        assert_eq!(
            count(
                db,
                "SELECT COUNT(*) AS value FROM module_artifact_activation_locks"
            )
            .await,
            1
        );
    }

    async fn advance_normally(db: &impl ConnectionTrait) {
        db.execute_unprepared("UPDATE registry_module_releases SET status = 'yanked'")
            .await
            .unwrap();
        db.execute_unprepared("DELETE FROM registry_module_releases")
            .await
            .unwrap();
        db.execute_unprepared(EXISTING).await.unwrap();
        assert_eq!(count(db, "SELECT revision AS value FROM registry_release_authority_revisions WHERE slug = 'sample'").await, 4);
        db.execute_unprepared(FRESH).await.unwrap();
        assert_eq!(count(db, "SELECT revision AS value FROM registry_release_authority_revisions WHERE slug = 'fresh'").await, 1);
    }

    #[tokio::test]
    async fn sqlite_registry_mutations_abort_if_witness_or_fence_write_is_ignored() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        setup(&SchemaManager::new(&db)).await;
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        for &(table, event, statement) in SUPPRESSED {
            db.execute_unprepared(&format!(
                "CREATE TRIGGER suppress_effect BEFORE {event} ON {table}
                 BEGIN SELECT RAISE(IGNORE); END"
            ))
            .await
            .unwrap();
            let error = db.execute_unprepared(statement).await.unwrap_err();
            assert!(error.to_string().contains("failed"), "{error}");
            assert_original(&db).await;
            db.execute_unprepared("DROP TRIGGER suppress_effect")
                .await
                .unwrap();
        }
        advance_normally(&db).await;
    }

    #[tokio::test]
    async fn sqlite_activation_owner_requires_an_existing_or_new_fence() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        setup(&SchemaManager::new(&db)).await;
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER suppress_effect BEFORE INSERT ON module_artifact_activation_locks
             BEGIN SELECT RAISE(IGNORE); END",
        )
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        crate::installation::acquire_artifact_activation_lock(
            &tx,
            &crate::ModuleInstallationScope::Platform,
            "sample",
        )
        .await
        .unwrap();
        assert!(
            crate::installation::acquire_artifact_activation_lock(
                &tx,
                &crate::ModuleInstallationScope::Platform,
                "fresh",
            )
            .await
            .is_err()
        );
        tx.rollback().await.unwrap();
        assert_original(&db).await;
    }

    #[tokio::test]
    async fn sqlite_missing_release_witness_blocks_cutover_without_reseed() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        setup(&SchemaManager::new(&db)).await;
        // Model a previously suppressed witness insert with the predecessor
        // trigger implementation; do not silently manufacture its history.
        db.execute_unprepared(
            "CREATE TRIGGER suppress_effect BEFORE INSERT ON registry_release_authority_revisions
             BEGIN SELECT RAISE(IGNORE); END",
        )
        .await
        .unwrap();
        db.execute_unprepared(FRESH).await.unwrap();
        let tx = db.begin().await.unwrap();
        let error = Migration.up(&SchemaManager::new(&tx)).await.unwrap_err();
        assert!(
            error.to_string().contains("offline recovery required"),
            "{error}"
        );
        tx.rollback().await.unwrap();
        assert_eq!(count(&db, "SELECT COUNT(*) AS value FROM registry_release_authority_revisions WHERE slug = 'fresh'").await, 0);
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
    async fn postgres_registry_mutations_abort_if_witness_or_fence_write_is_suppressed() {
        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("registry_effect_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let initial = transaction(&db, &schema).await;
        setup(&SchemaManager::new(&initial)).await;
        Migration.up(&SchemaManager::new(&initial)).await.unwrap();
        initial.execute_unprepared(
            "CREATE FUNCTION suppress_effect() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NULL; END $$"
        ).await.unwrap();
        initial.commit().await.unwrap();

        for &(table, event, statement) in SUPPRESSED {
            let tx = transaction(&db, &schema).await;
            tx.execute_unprepared(&format!(
                "CREATE TRIGGER suppress_effect BEFORE {event} ON {table}
                 FOR EACH ROW EXECUTE FUNCTION suppress_effect()"
            ))
            .await
            .unwrap();
            tx.commit().await.unwrap();
            let tx = transaction(&db, &schema).await;
            let error = tx.execute_unprepared(statement).await.unwrap_err();
            assert!(error.to_string().contains("failed"), "{error}");
            tx.rollback().await.unwrap();
            let verify = transaction(&db, &schema).await;
            assert_original(&verify).await;
            verify
                .execute_unprepared(&format!("DROP TRIGGER suppress_effect ON {table}"))
                .await
                .unwrap();
            verify.commit().await.unwrap();
        }
        // The canonical activation lock helper must not claim success
        // when either first insertion or an existing-row UPSERT is suppressed.
        for (event, slug) in [("INSERT", "fresh"), ("UPDATE", "sample")] {
            let tx = transaction(&db, &schema).await;
            tx.execute_unprepared(&format!(
                "CREATE TRIGGER suppress_effect BEFORE {event} ON module_artifact_activation_locks
                 FOR EACH ROW EXECUTE FUNCTION suppress_effect()"
            ))
            .await
            .unwrap();
            tx.commit().await.unwrap();
            let tx = transaction(&db, &schema).await;
            assert!(
                crate::installation::acquire_artifact_activation_lock(
                    &tx,
                    &crate::ModuleInstallationScope::Platform,
                    slug,
                )
                .await
                .is_err()
            );
            tx.rollback().await.unwrap();
            let verify = transaction(&db, &schema).await;
            assert_original(&verify).await;
            verify
                .execute_unprepared(
                    "DROP TRIGGER suppress_effect ON module_artifact_activation_locks",
                )
                .await
                .unwrap();
            verify.commit().await.unwrap();
        }
        let tx = transaction(&db, &schema).await;
        advance_normally(&tx).await;
        tx.commit().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
