//! Require registry owners to reserve slug and release-witness locks before row mutation.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE OR REPLACE FUNCTION registry_platform_slug_fence_is_held(target_slug TEXT)
RETURNS BOOLEAN LANGUAGE plpgsql STABLE AS $$
DECLARE lock_key BIGINT;
BEGIN
    IF target_slug IS NULL OR target_slug = '' THEN
        RETURN FALSE;
    END IF;
    lock_key := hashtextextended('rustok:module-artifact-platform:' || target_slug, 0);
    RETURN
        EXISTS (
            SELECT 1 FROM pg_locks
            WHERE locktype = 'advisory' AND pid = pg_backend_pid()
              AND granted AND mode = 'ExclusiveLock' AND objsubid = 1
              AND classid::bigint = ((lock_key >> 32) & 4294967295)
              AND objid::bigint = (lock_key & 4294967295)
        )
        AND EXISTS (
            SELECT 1 FROM pg_locks
            WHERE locktype = 'relation' AND pid = pg_backend_pid()
              AND relation = 'module_artifact_activation_locks'::regclass
              AND mode = 'RowExclusiveLock' AND granted
        )
        AND EXISTS (
            SELECT 1 FROM module_artifact_activation_locks
            WHERE scope_kind = 'platform' AND scope_tenant_key = 'platform'
              AND slug = target_slug
        )
        AND NOT row_security_active('module_artifact_activation_locks'::regclass)
        AND EXISTS (
            SELECT 1 FROM pg_locks
            WHERE locktype = 'relation' AND pid = pg_backend_pid()
              AND relation = 'registry_release_authority_revisions'::regclass
              AND mode = 'RowExclusiveLock' AND granted
        )
        AND NOT row_security_active('registry_release_authority_revisions'::regclass);
END $$;

-- BEFORE ROW triggers execute after PostgreSQL has locked the target tuple.
-- They validate earlier owner fences; they never acquire them at this point.
CREATE OR REPLACE FUNCTION registry_release_guard_platform_fence() RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE target_slug TEXT;
BEGIN
    IF TG_OP = 'TRUNCATE' THEN
        RAISE EXCEPTION 'Registry releases cannot be truncated' USING ERRCODE = '0A000';
    END IF;
    IF TG_OP = 'UPDATE' AND (
        NEW.slug IS DISTINCT FROM OLD.slug OR NEW.version IS DISTINCT FROM OLD.version
        OR NEW.id IS DISTINCT FROM OLD.id
    ) THEN
        RAISE EXCEPTION 'Registry release identity is immutable' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'DELETE' THEN target_slug := OLD.slug;
    ELSE target_slug := NEW.slug; END IF;
    IF NOT registry_platform_slug_fence_is_held(target_slug) THEN
        RAISE EXCEPTION 'Registry release owner fence must be acquired before release-row mutation'
            USING ERRCODE = '55P03';
    END IF;
    IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION registry_release_guard_authority_witness() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' OR TG_OP = 'TRUNCATE' THEN
        RAISE EXCEPTION 'Registry authority witness cannot be removed' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'UPDATE' THEN
        IF NEW.slug IS DISTINCT FROM OLD.slug OR NEW.version IS DISTINCT FROM OLD.version
           OR OLD.revision = 9223372036854775807 THEN
            RAISE EXCEPTION 'Registry authority witness identity or revision is immutable at exhaustion'
                USING ERRCODE = '23514';
        END IF;
        IF NEW.revision IS DISTINCT FROM OLD.revision + 1 THEN
            RAISE EXCEPTION 'Registry authority witness must advance by one' USING ERRCODE = '23514';
        END IF;
    ELSIF NEW.revision IS DISTINCT FROM 1 THEN
        RAISE EXCEPTION 'Registry authority witness must begin at one' USING ERRCODE = '23514';
    END IF;
    IF NOT registry_platform_slug_fence_is_held(NEW.slug) THEN
        RAISE EXCEPTION 'Registry authority witness owner fence must be acquired before witness mutation'
            USING ERRCODE = '55P03';
    END IF;
    RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION registry_release_advance_authority() RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE target_slug TEXT; target_version TEXT; current_revision BIGINT;
        expected_revision BIGINT; applied_revision BIGINT;
BEGIN
    IF TG_OP = 'UPDATE' AND NEW.status IS NOT DISTINCT FROM OLD.status
       AND NEW.checksum_sha256 IS NOT DISTINCT FROM OLD.checksum_sha256 THEN
        RETURN NEW;
    END IF;
    IF TG_OP = 'DELETE' THEN
        target_slug := OLD.slug; target_version := OLD.version;
    ELSE
        target_slug := NEW.slug; target_version := NEW.version;
    END IF;
    IF NOT registry_platform_slug_fence_is_held(target_slug) THEN
        RAISE EXCEPTION 'Registry release authority owner fence is missing' USING ERRCODE = '55P03';
    END IF;
    -- The owner reserved the witness relation and existing row before it
    -- acquired the release tuple. The trigger performs only the exact write.
    SELECT revision INTO current_revision FROM registry_release_authority_revisions
      WHERE slug = target_slug AND version = target_version;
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
END $$;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if SupportedBackend::new(manager.get_database_backend())? == SupportedBackend::Postgres {
            manager
                .get_connection()
                .execute_unprepared(POSTGRES)
                .await?;
        }
        // SQLite's single-writer transaction already serializes the platform
        // fence and witness triggers; its trigger contract is unchanged.
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if SupportedBackend::new(manager.get_database_backend())? == SupportedBackend::Postgres {
            return Err(DbErr::Migration(
                "registry owner-first fence ordering cannot be downgraded safely".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ModuleInstallationScope;
    use sea_orm::{
        Database, DatabaseConnection, DatabaseTransaction, DbBackend, Statement, TransactionTrait,
    };
    use uuid::Uuid;

    async fn transaction(db: &DatabaseConnection, schema: &str) -> DatabaseTransaction {
        let tx = crate::backend::begin_fenced_transaction(db).await.unwrap();
        tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        tx
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_registry_release_and_witness_mutations_require_preacquired_owner_fences() {
        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("registry_owner_fence_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();

        let setup = transaction(&db, &schema).await;
        setup
            .execute_unprepared(
                "CREATE TABLE module_artifact_activation_locks (
                scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL,
                PRIMARY KEY (scope_kind, scope_tenant_key, slug));
             CREATE TABLE registry_module_releases (
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, version TEXT NOT NULL,
                status TEXT NOT NULL, checksum_sha256 TEXT, metadata TEXT,
                UNIQUE (slug, version));",
            )
            .await
            .unwrap();
        super::super::m20261127_000096_registry_release_authority::Migration
            .up(&SchemaManager::new(&setup))
            .await
            .unwrap();
        super::super::m20261127_000098_registry_platform_lock_order::Migration
            .up(&SchemaManager::new(&setup))
            .await
            .unwrap();
        super::super::m20261127_000101_registry_authority_witness_integrity::Migration
            .up(&SchemaManager::new(&setup))
            .await
            .unwrap();
        super::super::m20261201_000218_require_registry_witness_effect::Migration
            .up(&SchemaManager::new(&setup))
            .await
            .unwrap();
        Migration.up(&SchemaManager::new(&setup)).await.unwrap();
        setup.commit().await.unwrap();

        let unfenced = transaction(&db, &schema).await;
        assert!(
            crate::installation::acquire_registry_release_authority_fence(
                &unfenced, "sample", "1.0.0",
            )
            .await
            .is_err(),
            "the witness fence must not be acquired before the platform slug fence"
        );
        unfenced.rollback().await.unwrap();

        let raw_insert = transaction(&db, &schema).await;
        let error = raw_insert
            .execute_unprepared(
                "INSERT INTO registry_module_releases
             (id, slug, version, status, checksum_sha256)
             VALUES ('release-raw', 'sample', '1.0.0', 'active', 'digest')",
            )
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Registry release owner fence must be acquired"),
            "{error}"
        );
        raw_insert.rollback().await.unwrap();

        let insert = transaction(&db, &schema).await;
        crate::installation::acquire_artifact_activation_lock(
            &insert,
            &ModuleInstallationScope::Platform,
            "sample",
        )
        .await
        .unwrap();
        crate::installation::acquire_registry_release_authority_fence(&insert, "sample", "1.0.0")
            .await
            .unwrap();
        insert
            .execute_unprepared(
                "INSERT INTO registry_module_releases
             (id, slug, version, status, checksum_sha256)
             VALUES ('release-1', 'sample', '1.0.0', 'active', 'digest')",
            )
            .await
            .unwrap();
        insert.commit().await.unwrap();

        let raw_update = transaction(&db, &schema).await;
        let error = raw_update
            .execute_unprepared(
                "UPDATE registry_module_releases SET status = 'yanked'
             WHERE slug = 'sample' AND version = '1.0.0'",
            )
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Registry release owner fence must be acquired"),
            "{error}"
        );
        raw_update.rollback().await.unwrap();

        let raw_witness = transaction(&db, &schema).await;
        let error = raw_witness
            .execute_unprepared(
                "UPDATE registry_release_authority_revisions SET revision = revision + 1
             WHERE slug = 'sample' AND version = '1.0.0'",
            )
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Registry authority witness owner fence must be acquired"),
            "{error}"
        );
        raw_witness.rollback().await.unwrap();

        let update = transaction(&db, &schema).await;
        crate::installation::acquire_artifact_activation_lock(
            &update,
            &ModuleInstallationScope::Platform,
            "sample",
        )
        .await
        .unwrap();
        crate::installation::acquire_registry_release_authority_fence(&update, "sample", "1.0.0")
            .await
            .unwrap();
        update
            .execute_unprepared(
                "UPDATE registry_module_releases SET status = 'yanked'
             WHERE slug = 'sample' AND version = '1.0.0'",
            )
            .await
            .unwrap();
        let witness = update
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT revision FROM registry_release_authority_revisions
             WHERE slug = 'sample' AND version = '1.0.0'",
            ))
            .await
            .unwrap()
            .unwrap();
        let revision: i64 = witness.try_get("", "revision").unwrap();
        assert_eq!(revision, 2);
        update.commit().await.unwrap();

        let raw_delete = transaction(&db, &schema).await;
        let error = raw_delete
            .execute_unprepared(
                "DELETE FROM registry_module_releases
             WHERE slug = 'sample' AND version = '1.0.0'",
            )
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Registry release owner fence must be acquired"),
            "{error}"
        );
        raw_delete.rollback().await.unwrap();

        let delete = transaction(&db, &schema).await;
        crate::installation::acquire_artifact_activation_lock(
            &delete,
            &ModuleInstallationScope::Platform,
            "sample",
        )
        .await
        .unwrap();
        crate::installation::acquire_registry_release_authority_fence(&delete, "sample", "1.0.0")
            .await
            .unwrap();
        let deleted = delete
            .execute_unprepared(
                "DELETE FROM registry_module_releases
             WHERE slug = 'sample' AND version = '1.0.0'",
            )
            .await
            .unwrap();
        assert_eq!(deleted.rows_affected(), 1);
        let witness = delete
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT revision FROM registry_release_authority_revisions
             WHERE slug = 'sample' AND version = '1.0.0'",
            ))
            .await
            .unwrap()
            .unwrap();
        let revision: i64 = witness.try_get("", "revision").unwrap();
        assert_eq!(revision, 3);
        delete.commit().await.unwrap();

        let maintenance = transaction(&db, &schema).await;
        maintenance
            .execute_unprepared("LOCK TABLE registry_release_authority_revisions IN SHARE MODE")
            .await
            .unwrap();
        let blocked = transaction(&db, &schema).await;
        crate::installation::acquire_artifact_activation_lock(
            &blocked,
            &ModuleInstallationScope::Platform,
            "sample",
        )
        .await
        .unwrap();
        assert!(
            crate::installation::acquire_registry_release_authority_fence(
                &blocked, "sample", "1.0.0"
            )
            .await
            .is_err(),
            "witness relation contention must fail before a release row is locked"
        );
        blocked.rollback().await.unwrap();
        maintenance.rollback().await.unwrap();

        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
