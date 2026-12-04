//! Verify the exact successor for static and artifact relation-owned generation effects.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

async fn install_postgres(db: &impl ConnectionTrait) -> Result<(), DbErr> {
    // Drain existing relation writers, including transactions with queued
    // deferred effects. Do not wait below earlier owner locks at cutover.
    db.execute_unprepared(
        "LOCK TABLE roles, user_roles, role_permissions, rbac_artifact_role_permissions, rbac_invalidation_state IN SHARE ROW EXCLUSIVE MODE NOWAIT",
    ).await?;
    for (function, busy) in [
        (
            "rbac_advance_static_relation_generation",
            "Static RBAC invalidation watermark busy",
        ),
        (
            "rbac_advance_artifact_grant_generation",
            "Artifact grant invalidation watermark busy",
        ),
    ] {
        db.execute_unprepared(&format!(r#"
CREATE OR REPLACE FUNCTION {function}() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    predecessor bigint;
    successor bigint;
    returned bigint;
    persisted bigint;
BEGIN
    LOCK TABLE rbac_invalidation_state IN ROW EXCLUSIVE MODE NOWAIT;
    IF row_security_active('rbac_invalidation_state'::regclass) THEN
        RAISE EXCEPTION 'RBAC invalidation watermark visibility incomplete' USING ERRCODE = '42501';
    END IF;
    SELECT generation INTO predecessor FROM rbac_invalidation_state
      WHERE scope = 'permissions' AND generation >= 0 AND generation < 9223372036854775807
      FOR UPDATE NOWAIT;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'RBAC invalidation watermark missing, invalid or exhausted' USING ERRCODE = '23514';
    END IF;
    successor := predecessor + 1;
    UPDATE rbac_invalidation_state SET generation = successor, updated_at = CURRENT_TIMESTAMP
      WHERE scope = 'permissions' AND generation = predecessor
      RETURNING generation INTO returned;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'RBAC invalidation watermark update failed' USING ERRCODE = '23514';
    END IF;
    SELECT generation INTO persisted FROM rbac_invalidation_state WHERE scope = 'permissions';
    IF returned IS DISTINCT FROM successor OR persisted IS DISTINCT FROM successor THEN
        RAISE EXCEPTION 'RBAC invalidation watermark exact successor mismatch' USING ERRCODE = '23514';
    END IF;
    RETURN NULL;
EXCEPTION WHEN lock_not_available THEN
    RAISE EXCEPTION '{busy}' USING ERRCODE = '55P03';
END $$;
"#)).await?;
    }
    Ok(())
}

// SQLite trigger bodies have no local variables and cannot use RETURNING.
// The command view's NEW row carries the expected successor across the
// UPDATE and its AFTER triggers, with no second persistent authority.
const SQLITE_STEP: &str = r#"
CREATE VIEW rbac_relation_generation_step AS
    SELECT CAST(NULL AS INTEGER) AS generation WHERE 0;
CREATE TRIGGER rbac_relation_generation_step_insert
INSTEAD OF INSERT ON rbac_relation_generation_step
BEGIN
    SELECT RAISE(ABORT, 'RBAC invalidation watermark missing, invalid or exhausted')
      WHERE typeof(NEW.generation) <> 'integer' OR NEW.generation < 1
        OR NOT EXISTS (SELECT 1 FROM rbac_invalidation_state
            WHERE scope = 'permissions' AND typeof(generation) = 'integer'
              AND generation >= 0 AND generation = NEW.generation - 1);
    UPDATE rbac_invalidation_state SET generation = NEW.generation, updated_at = CURRENT_TIMESTAMP
      WHERE scope = 'permissions' AND generation = NEW.generation - 1;
    SELECT RAISE(ABORT, 'RBAC invalidation watermark update failed')
      WHERE changes() <> 1;
    SELECT RAISE(ABORT, 'RBAC invalidation watermark exact successor mismatch')
      WHERE NOT EXISTS (SELECT 1 FROM rbac_invalidation_state
          WHERE scope = 'permissions' AND typeof(generation) = 'integer'
            AND generation = NEW.generation);
END;
"#;

const SQLITE_ADVANCE: &str = r#"
    INSERT INTO rbac_relation_generation_step(generation)
    VALUES ((SELECT generation + 1 FROM rbac_invalidation_state
        WHERE scope = 'permissions' AND typeof(generation) = 'integer'
          AND generation >= 0 AND generation < 9223372036854775807));
"#;

async fn install_sqlite(db: &impl ConnectionTrait) -> Result<(), DbErr> {
    db.execute_unprepared("UPDATE rbac_invalidation_state SET generation = generation WHERE 0")
        .await?;
    db.execute_unprepared(SQLITE_STEP).await?;
    for (table, prefix, predicate) in [
        (
            "user_roles",
            "rbac_static_user_roles_generation",
            "WHEN NEW.user_id IS NOT OLD.user_id OR NEW.role_id IS NOT OLD.role_id",
        ),
        (
            "role_permissions",
            "rbac_static_role_permissions_generation",
            "WHEN NEW.role_id IS NOT OLD.role_id OR NEW.permission_id IS NOT OLD.permission_id",
        ),
        (
            "rbac_artifact_role_permissions",
            "rbac_artifact_grant_generation",
            "WHEN NEW.tenant_id IS NOT OLD.tenant_id OR NEW.role_id IS NOT OLD.role_id OR NEW.artifact_permission_id IS NOT OLD.artifact_permission_id OR NEW.permission_scope_key IS NOT OLD.permission_scope_key",
        ),
    ] {
        for (event, filter) in [("INSERT", ""), ("DELETE", ""), ("UPDATE", predicate)] {
            db.execute_unprepared(&format!(
                "DROP TRIGGER {prefix}_{event};
                 CREATE TRIGGER {prefix}_{event} AFTER {event} ON {table} {filter}
                 BEGIN {SQLITE_ADVANCE} END;"
            ))
            .await?;
        }
    }
    db.execute_unprepared(&format!(
        "DROP TRIGGER rbac_static_role_identity_generation;
         CREATE TRIGGER rbac_static_role_identity_generation AFTER UPDATE ON roles
         WHEN NEW.tenant_id IS NOT OLD.tenant_id OR NEW.slug IS NOT OLD.slug OR NEW.is_system IS NOT OLD.is_system
         BEGIN {SQLITE_ADVANCE} END;"
    )).await?;
    Ok(())
}

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => install_postgres(manager.get_connection()).await,
            DatabaseBackend::Sqlite => install_sqlite(manager.get_connection()).await,
            _ => Err(DbErr::Migration(
                "unsupported RBAC generation backend".into(),
            )),
        }
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "exact RBAC generation coupling cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read_permission_invalidation_generation;
    use sea_orm::{
        Database, DatabaseConnection, DatabaseTransaction, IsolationLevel, TransactionTrait,
    };

    const MEMBERSHIP: &str = "INSERT INTO user_roles VALUES ('00000000-0000-0000-0000-000000000003','00000000-0000-0000-0000-000000000004','00000000-0000-0000-0000-000000000001')";
    const GRANT: &str = "INSERT INTO role_permissions VALUES ('00000000-0000-0000-0000-000000000005','00000000-0000-0000-0000-000000000001','00000000-0000-0000-0000-000000000006')";
    const ARTIFACT: &str = "INSERT INTO rbac_artifact_role_permissions VALUES ('00000000-0000-0000-0000-000000000007','00000000-0000-0000-0000-000000000002','00000000-0000-0000-0000-000000000001','00000000-0000-0000-0000-000000000008','platform')";
    const ROLE: &str = "UPDATE roles SET slug = 'author'";

    async fn setup(db: &DatabaseTransaction) {
        db.execute_unprepared(
            "CREATE TABLE roles (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, slug TEXT NOT NULL, is_system BOOLEAN NOT NULL);
             CREATE TABLE user_roles (id UUID PRIMARY KEY, user_id UUID NOT NULL, role_id UUID NOT NULL);
             CREATE TABLE role_permissions (id UUID PRIMARY KEY, role_id UUID NOT NULL, permission_id UUID NOT NULL);
             CREATE TABLE rbac_artifact_role_permissions (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, role_id UUID NOT NULL, artifact_permission_id UUID NOT NULL, permission_scope_key TEXT NOT NULL);
             CREATE TABLE rbac_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL, updated_at TIMESTAMP NOT NULL);
             INSERT INTO rbac_invalidation_state VALUES ('permissions', 0, CURRENT_TIMESTAMP);
             INSERT INTO roles VALUES ('00000000-0000-0000-0000-000000000001','00000000-0000-0000-0000-000000000002','editor',FALSE);",
        ).await.unwrap();
        let manager = SchemaManager::new(db);
        crate::m20261127_000012_fence_rbac_invalidation_generation::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::m20261127_000017_couple_artifact_grant_generation::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::m20261127_000207_couple_static_relation_generation::Migration
            .up(&manager)
            .await
            .unwrap();
        let initial = read_permission_invalidation_generation(db).await.unwrap();
        Migration.up(&manager).await.unwrap();
        assert_eq!(
            read_permission_invalidation_generation(db).await.unwrap(),
            initial
        );
    }

    #[tokio::test]
    async fn sqlite_all_relation_effects_require_exact_persisted_successor() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tx = db.begin().await.unwrap();
        setup(&tx).await;
        tx.commit().await.unwrap();
        let initial = read_permission_invalidation_generation(&db).await.unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER rewrite_generation AFTER UPDATE OF generation ON rbac_invalidation_state
             WHEN NEW.generation = OLD.generation + 1
             BEGIN UPDATE rbac_invalidation_state SET generation = NEW.generation + 2 WHERE scope = NEW.scope; END;",
        ).await.unwrap();
        for mutation in [MEMBERSHIP, GRANT, ARTIFACT, ROLE] {
            let error = db.execute_unprepared(mutation).await.unwrap_err();
            assert!(
                error.to_string().contains("exact successor mismatch"),
                "{error}"
            );
            assert_eq!(
                read_permission_invalidation_generation(&db).await.unwrap(),
                initial
            );
        }
        db.execute_unprepared("DROP TRIGGER rewrite_generation")
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER suppress_generation BEFORE UPDATE ON rbac_invalidation_state
             BEGIN SELECT RAISE(IGNORE); END;",
        )
        .await
        .unwrap();
        for mutation in [MEMBERSHIP, GRANT, ARTIFACT, ROLE] {
            let error = db.execute_unprepared(mutation).await.unwrap_err();
            assert!(
                error.to_string().contains("watermark update failed"),
                "{error}"
            );
        }
        db.execute_unprepared("DROP TRIGGER suppress_generation")
            .await
            .unwrap();
        for (offset, mutation) in [MEMBERSHIP, GRANT, ARTIFACT, ROLE].into_iter().enumerate() {
            db.execute_unprepared(mutation).await.unwrap();
            assert_eq!(
                read_permission_invalidation_generation(&db).await.unwrap(),
                initial + offset as u64 + 1
            );
        }
        db.execute_unprepared(ROLE).await.unwrap();
        db.execute_unprepared("UPDATE user_roles SET role_id = role_id; UPDATE role_permissions SET permission_id = permission_id; UPDATE rbac_artifact_role_permissions SET permission_scope_key = permission_scope_key").await.unwrap();
        assert_eq!(
            read_permission_invalidation_generation(&db).await.unwrap(),
            initial + 4
        );
        assert!(
            db.execute_unprepared("INSERT INTO rbac_relation_generation_step VALUES (100)")
                .await
                .is_err()
        );
        db.execute_unprepared(
            "UPDATE rbac_invalidation_state SET generation = 9223372036854775807",
        )
        .await
        .unwrap();
        assert!(
            db.execute_unprepared("DELETE FROM user_roles")
                .await
                .is_err()
        );
        assert_eq!(
            read_permission_invalidation_generation(&db).await.unwrap(),
            i64::MAX as u64
        );
    }

    async fn transaction(db: &DatabaseConnection, schema: &str) -> DatabaseTransaction {
        let tx = db
            .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
            .await
            .unwrap();
        tx.execute_unprepared(&format!(
            "SET LOCAL search_path TO {schema}; SET LOCAL statement_timeout = '3s'"
        ))
        .await
        .unwrap();
        tx
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_RBAC_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_deferred_relation_effects_reject_rewritten_successors() {
        let db = Database::connect(std::env::var("RUSTOK_RBAC_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let schema = format!("rbac_generation_step_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let init = transaction(&db, &schema).await;
        setup(&init).await;
        let initial = read_permission_invalidation_generation(&init)
            .await
            .unwrap();
        init.execute_unprepared(
            "CREATE FUNCTION rewrite_generation() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN NEW.generation := NEW.generation + 1; RETURN NEW; END $$;
             CREATE TRIGGER rewrite_generation BEFORE UPDATE ON rbac_invalidation_state
             FOR EACH ROW EXECUTE FUNCTION rewrite_generation();",
        )
        .await
        .unwrap();
        init.commit().await.unwrap();
        for mutation in [MEMBERSHIP, GRANT, ARTIFACT, ROLE] {
            let tx = transaction(&db, &schema).await;
            tx.execute_unprepared(mutation).await.unwrap();
            let error = tx.commit().await.unwrap_err();
            assert!(
                error.to_string().contains("exact successor mismatch"),
                "{error}"
            );
            let verify = transaction(&db, &schema).await;
            assert_eq!(
                read_permission_invalidation_generation(&verify)
                    .await
                    .unwrap(),
                initial
            );
            verify.rollback().await.unwrap();
        }
        let tx = transaction(&db, &schema).await;
        tx.execute_unprepared("DROP TRIGGER rewrite_generation ON rbac_invalidation_state")
            .await
            .unwrap();
        for mutation in [MEMBERSHIP, GRANT, ARTIFACT, ROLE] {
            tx.execute_unprepared(mutation).await.unwrap();
        }
        tx.commit().await.unwrap();
        let verify = transaction(&db, &schema).await;
        assert_eq!(
            read_permission_invalidation_generation(&verify)
                .await
                .unwrap(),
            initial + 4
        );
        verify.rollback().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
