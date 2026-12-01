//! Close late relation/tuple waits and raw tenant fence birth beneath the platform slug gate.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE OR REPLACE FUNCTION module_activation_fence_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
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
    -- All scopes share the platform slug gate. An INSERT must own it
    -- before a unique-key wait, and an UPDATE may already own the row.
    IF NOT pg_try_advisory_xact_lock(hashtextextended('rustok:module-artifact-platform:' || NEW.slug, 0)) THEN
        RAISE EXCEPTION 'Artifact activation platform fence busy' USING ERRCODE = '55P03';
    END IF;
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
            let db = manager.get_connection();
            db.execute_unprepared(
                "LOCK TABLE module_artifact_activation_locks IN SHARE ROW EXCLUSIVE MODE NOWAIT",
            )
            .await?;
            db.execute_unprepared(POSTGRES).await?;
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "activation scope fence cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ModuleInstallationScope;
    use crate::installation::acquire_artifact_activation_lock;
    use sea_orm::{Database, DatabaseConnection, DatabaseTransaction, TransactionTrait};
    use std::time::Duration;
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
    async fn postgres_activation_fence_rejects_late_relation_tuple_and_tenant_birth() {
        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let schema = format!("activation_scopes_{}", Uuid::new_v4().simple());
        let slug = format!("sample_{}", Uuid::new_v4().simple());
        let tenant_id = Uuid::new_v4();
        let tenant_scope = ModuleInstallationScope::Tenant { tenant_id };
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let setup = transaction(&db, &schema).await;
        setup
            .execute_unprepared(
                "CREATE TABLE module_artifact_activation_locks (
                scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL,
                selection_generation BIGINT NOT NULL DEFAULT 0,
                PRIMARY KEY (scope_kind, scope_tenant_key, slug));",
            )
            .await
            .unwrap();
        // Install the same guard trigger bindings used by the predecessor.
        setup.execute_unprepared(
            "CREATE FUNCTION module_activation_fence_guard() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$;
             CREATE TRIGGER module_activation_fence_guard BEFORE INSERT OR UPDATE OR DELETE
               ON module_artifact_activation_locks FOR EACH ROW EXECUTE FUNCTION module_activation_fence_guard();
             CREATE TRIGGER module_activation_fence_no_truncate BEFORE TRUNCATE
               ON module_artifact_activation_locks FOR EACH STATEMENT EXECUTE FUNCTION module_activation_fence_guard();"
        ).await.unwrap();
        Migration.up(&SchemaManager::new(&setup)).await.unwrap();
        acquire_artifact_activation_lock(&setup, &ModuleInstallationScope::Platform, &slug)
            .await
            .unwrap();
        setup.commit().await.unwrap();

        for lock in [
            "LOCK TABLE module_artifact_activation_locks IN SHARE MODE".to_string(),
            format!(
                "SELECT 1 FROM module_artifact_activation_locks WHERE slug = '{slug}' FOR UPDATE"
            ),
        ] {
            let holder = transaction(&db, &schema).await;
            holder.execute_unprepared(&lock).await.unwrap();
            let writer = transaction(&db, &schema).await;
            let error = tokio::time::timeout(
                Duration::from_secs(3),
                acquire_artifact_activation_lock(
                    &writer,
                    &ModuleInstallationScope::Platform,
                    &slug,
                ),
            )
            .await
            .expect("late fence acquisition must not wait")
            .unwrap_err();
            assert!(
                error.to_string().contains("lock") || error.to_string().contains("55P03"),
                "{error}"
            );
            writer.rollback().await.unwrap();
            holder.rollback().await.unwrap();
        }

        // First tenant-row birth and later raw tenant updates share the
        // existing slug gate, just like a raw platform fence birth.
        for existing in [false, true] {
            let holder = transaction(&db, &schema).await;
            acquire_artifact_activation_lock(&holder, &ModuleInstallationScope::Platform, &slug)
                .await
                .unwrap();
            let raw = transaction(&db, &schema).await;
            let statement = if existing {
                format!(
                    "UPDATE module_artifact_activation_locks SET selection_generation = 1 WHERE scope_kind = 'tenant' AND scope_tenant_key = '{tenant_id}' AND slug = '{slug}'"
                )
            } else {
                format!(
                    "INSERT INTO module_artifact_activation_locks (scope_kind, scope_tenant_key, slug) VALUES ('tenant', '{tenant_id}', '{slug}')"
                )
            };
            let error =
                tokio::time::timeout(Duration::from_secs(3), raw.execute_unprepared(&statement))
                    .await
                    .expect("raw tenant fence must not wait")
                    .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("Artifact activation platform fence busy"),
                "{error}"
            );
            raw.rollback().await.unwrap();
            acquire_artifact_activation_lock(&holder, &tenant_scope, &slug)
                .await
                .unwrap();
            holder.commit().await.unwrap();
        }
        let check = transaction(&db, &schema).await;
        acquire_artifact_activation_lock(&check, &ModuleInstallationScope::Platform, &slug)
            .await
            .unwrap();
        acquire_artifact_activation_lock(&check, &tenant_scope, &slug)
            .await
            .unwrap();
        check.commit().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
