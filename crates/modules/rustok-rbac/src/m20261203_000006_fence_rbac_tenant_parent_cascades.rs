//! Tenant parent cascades must pre-admit RBAC children and preserve artifact grant authority.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

// Shared by the fresh install and the forward repair. Keep this migration's
// function body stable; any later behavior change must install a new revision.
pub(crate) const POSTGRES_CASCADE_FUNCTION: &str = r#"
CREATE OR REPLACE FUNCTION rbac_fence_static_parent_cascade() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME = 'users' THEN
        LOCK TABLE user_roles IN ROW EXCLUSIVE MODE NOWAIT;
        LOCK TABLE roles IN ROW SHARE MODE NOWAIT;
        IF row_security_active('user_roles'::regclass) OR row_security_active('roles'::regclass)
           OR row_security_active('users'::regclass) THEN
            RAISE EXCEPTION 'RBAC cascade visibility incomplete' USING ERRCODE = '42501';
        END IF;
        PERFORM 1 FROM user_roles WHERE user_id = OLD.id ORDER BY id FOR UPDATE NOWAIT;
    ELSIF TG_TABLE_NAME = 'roles' THEN
        LOCK TABLE users, user_roles, role_permissions,
            rbac_artifact_role_permissions IN ROW EXCLUSIVE MODE NOWAIT;
        LOCK TABLE permissions IN ROW SHARE MODE NOWAIT;
        IF row_security_active('users'::regclass) OR row_security_active('roles'::regclass)
           OR row_security_active('user_roles'::regclass) OR row_security_active('role_permissions'::regclass)
           OR row_security_active('permissions'::regclass)
           OR row_security_active('rbac_artifact_role_permissions'::regclass) THEN
            RAISE EXCEPTION 'RBAC cascade visibility incomplete' USING ERRCODE = '42501';
        END IF;
        -- A role DELETE already owns a later authority parent. Never wait
        -- for a user whose membership revision the cascade must advance.
        PERFORM 1 FROM users u WHERE EXISTS (
            SELECT 1 FROM user_roles m WHERE m.role_id = OLD.id AND m.user_id = u.id
        ) ORDER BY u.id FOR NO KEY UPDATE OF u NOWAIT;
        PERFORM 1 FROM user_roles WHERE role_id = OLD.id ORDER BY id FOR UPDATE NOWAIT;
        PERFORM 1 FROM role_permissions WHERE role_id = OLD.id ORDER BY id FOR UPDATE NOWAIT;
        -- Check owner-managed live grants before the restrictive parent FK;
        -- never let parent deletion act as an implicit grant revocation.
        PERFORM 1 FROM rbac_artifact_role_permissions
            WHERE tenant_id = OLD.tenant_id AND role_id = OLD.id
            ORDER BY artifact_permission_id FOR UPDATE NOWAIT;
        IF FOUND THEN
            RAISE EXCEPTION 'RBAC role has active artifact grants; revoke them before deletion'
                USING ERRCODE = '23514';
        END IF;
    ELSIF TG_TABLE_NAME = 'permissions' THEN
        LOCK TABLE roles, role_permissions IN ROW EXCLUSIVE MODE NOWAIT;
        IF row_security_active('roles'::regclass) OR row_security_active('permissions'::regclass)
           OR row_security_active('role_permissions'::regclass) THEN
            RAISE EXCEPTION 'RBAC cascade visibility incomplete' USING ERRCODE = '42501';
        END IF;
        PERFORM 1 FROM roles r WHERE EXISTS (
            SELECT 1 FROM role_permissions g WHERE g.permission_id = OLD.id AND g.role_id = r.id
        ) ORDER BY r.id FOR NO KEY UPDATE OF r NOWAIT;
        PERFORM 1 FROM role_permissions WHERE permission_id = OLD.id ORDER BY id FOR UPDATE NOWAIT;
    ELSIF TG_TABLE_NAME = 'tenants' THEN
        -- The outer tenant row is already locked. Acquire all RBAC parent
        -- and relation rows in the same users -> roles -> permissions ->
        -- membership/grants order used by tenant-scoped authority writers.
        LOCK TABLE users, roles, permissions, user_roles, role_permissions,
            rbac_artifact_role_permissions IN ROW EXCLUSIVE MODE NOWAIT;
        IF row_security_active('users'::regclass) OR row_security_active('roles'::regclass)
           OR row_security_active('permissions'::regclass)
           OR row_security_active('user_roles'::regclass)
           OR row_security_active('role_permissions'::regclass)
           OR row_security_active('rbac_artifact_role_permissions'::regclass) THEN
            RAISE EXCEPTION 'RBAC tenant cascade visibility incomplete' USING ERRCODE = '42501';
        END IF;
        PERFORM 1 FROM users WHERE tenant_id = OLD.id ORDER BY id FOR UPDATE NOWAIT;
        PERFORM 1 FROM roles WHERE tenant_id = OLD.id ORDER BY id FOR UPDATE NOWAIT;
        PERFORM 1 FROM permissions WHERE tenant_id = OLD.id ORDER BY id FOR UPDATE NOWAIT;
        IF EXISTS (
            SELECT 1 FROM roles WHERE tenant_id = OLD.id AND lower(slug) = 'super_admin'
        ) THEN
            RAISE EXCEPTION 'RBAC tenant with reserved super_admin role cannot be hard-deleted'
                USING ERRCODE = '23514';
        END IF;
        PERFORM 1 FROM user_roles m WHERE
            EXISTS (SELECT 1 FROM users u WHERE u.id = m.user_id AND u.tenant_id = OLD.id)
            OR EXISTS (SELECT 1 FROM roles r WHERE r.id = m.role_id AND r.tenant_id = OLD.id)
            ORDER BY m.id FOR UPDATE NOWAIT;
        PERFORM 1 FROM role_permissions g WHERE
            EXISTS (SELECT 1 FROM roles r WHERE r.id = g.role_id AND r.tenant_id = OLD.id)
            OR EXISTS (SELECT 1 FROM permissions p WHERE p.id = g.permission_id AND p.tenant_id = OLD.id)
            ORDER BY g.id FOR UPDATE NOWAIT;
        PERFORM 1 FROM rbac_artifact_role_permissions
            WHERE tenant_id = OLD.id
            ORDER BY role_id, artifact_permission_id FOR UPDATE NOWAIT;
        IF FOUND THEN
            RAISE EXCEPTION 'RBAC tenant has active artifact grants; revoke them before deletion'
                USING ERRCODE = '23514';
        END IF;

        -- Remove owner-owned static relations before FK parent actions. This
        -- lets the role lifecycle guard distinguish a tenant-wide teardown
        -- from deleting an assigned role, and advances the existing durable
        -- generation through the normal deferred relation triggers.
        DELETE FROM user_roles m WHERE
            EXISTS (SELECT 1 FROM users u WHERE u.id = m.user_id AND u.tenant_id = OLD.id)
            OR EXISTS (SELECT 1 FROM roles r WHERE r.id = m.role_id AND r.tenant_id = OLD.id);
        DELETE FROM role_permissions g WHERE
            EXISTS (SELECT 1 FROM roles r WHERE r.id = g.role_id AND r.tenant_id = OLD.id)
            OR EXISTS (SELECT 1 FROM permissions p WHERE p.id = g.permission_id AND p.tenant_id = OLD.id);
    ELSE
        RAISE EXCEPTION 'Unknown static RBAC cascade parent' USING ERRCODE = '23514';
    END IF;
    RETURN OLD;
EXCEPTION WHEN lock_not_available THEN
    RAISE EXCEPTION 'RBAC static parent cascade fence busy' USING ERRCODE = '55P03';
END; $$;
"#;

const POSTGRES_TENANT_TRIGGER: &str = r#"
CREATE TRIGGER rbac_tenant_static_cascade_fence BEFORE DELETE ON tenants
FOR EACH ROW EXECUTE FUNCTION rbac_fence_static_parent_cascade();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER rbac_role_artifact_grant_delete_guard
BEFORE DELETE ON roles
WHEN EXISTS (
    SELECT 1 FROM rbac_artifact_role_permissions
    WHERE tenant_id = OLD.tenant_id AND role_id = OLD.id
)
BEGIN
    SELECT RAISE(ABORT, 'RBAC role has active artifact grants; revoke them before deletion');
END;

CREATE TRIGGER rbac_tenant_static_cascade_fence
BEFORE DELETE ON tenants
BEGIN
    SELECT RAISE(ABORT, 'RBAC tenant with reserved super_admin role cannot be hard-deleted')
      WHERE EXISTS (
        SELECT 1 FROM roles WHERE tenant_id = OLD.id AND lower(slug) = 'super_admin'
      );
    SELECT RAISE(ABORT, 'RBAC tenant has active artifact grants; revoke them before deletion')
      WHERE EXISTS (
        SELECT 1 FROM rbac_artifact_role_permissions WHERE tenant_id = OLD.id
      );
    DELETE FROM user_roles
      WHERE EXISTS (SELECT 1 FROM users u WHERE u.id = user_roles.user_id AND u.tenant_id = OLD.id)
         OR EXISTS (SELECT 1 FROM roles r WHERE r.id = user_roles.role_id AND r.tenant_id = OLD.id);
    DELETE FROM role_permissions
      WHERE EXISTS (SELECT 1 FROM roles r WHERE r.id = role_permissions.role_id AND r.tenant_id = OLD.id)
         OR EXISTS (SELECT 1 FROM permissions p WHERE p.id = role_permissions.permission_id AND p.tenant_id = OLD.id);
END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                manager
                    .get_connection()
                    .execute_unprepared(&format!(
                        "{POSTGRES_CASCADE_FUNCTION}{POSTGRES_TENANT_TRIGGER}"
                    ))
                    .await?;
                Ok(())
            }
            // SQLite serializes writers; owner triggers still prevent orphaned
            // artifact grants and remove static relations before parent cascades.
            DatabaseBackend::Sqlite => {
                manager.get_connection().execute_unprepared(SQLITE).await?;
                Ok(())
            }
            _ => Err(DbErr::Migration(
                "unsupported RBAC tenant cascade fence database".into(),
            )),
        }
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "RBAC tenant cascade fence cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::{
        Database, DatabaseConnection, DatabaseTransaction, Statement, TransactionTrait,
    };
    use std::time::Duration;
    use uuid::Uuid;

    const T: &str = "10000000-0000-0000-0000-000000000001";
    const OTHER_TENANT: &str = "10000000-0000-0000-0000-000000000002";
    const SUPERADMIN_TENANT: &str = "10000000-0000-0000-0000-000000000003";
    const U: &str = "20000000-0000-0000-0000-000000000001";
    const OTHER_USER: &str = "20000000-0000-0000-0000-000000000002";
    const R: &str = "30000000-0000-0000-0000-000000000001";
    const OTHER_ROLE: &str = "30000000-0000-0000-0000-000000000002";
    const SUPERADMIN_ROLE: &str = "30000000-0000-0000-0000-000000000003";
    const P: &str = "40000000-0000-0000-0000-000000000001";
    const OTHER_PERMISSION: &str = "40000000-0000-0000-0000-000000000002";
    const M: &str = "50000000-0000-0000-0000-000000000001";
    const OTHER_MEMBERSHIP: &str = "50000000-0000-0000-0000-000000000002";
    const G: &str = "60000000-0000-0000-0000-000000000001";
    const OTHER_GRANT: &str = "60000000-0000-0000-0000-000000000002";
    const OPERATION: &str = "70000000-0000-0000-0000-000000000001";

    async fn tx(db: &DatabaseConnection, schema: &str) -> DatabaseTransaction {
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        tx
    }

    async fn value(tx: &DatabaseTransaction, sql: &str) -> i64 {
        tx.query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            sql.to_owned(),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "value")
        .unwrap()
    }

    async fn reject_busy(db: &DatabaseConnection, schema: &str, lock: &str, deletion: &str) {
        let holder = tx(db, schema).await;
        holder.execute_unprepared(lock).await.unwrap();
        let writer = tx(db, schema).await;
        let error =
            tokio::time::timeout(Duration::from_secs(3), writer.execute_unprepared(deletion))
                .await
                .expect("RBAC tenant cascade must not wait")
                .unwrap_err();
        assert_eq!(
            rustok_core::resilience::retry::PostgresTransactionConflict::classify(
                DatabaseBackend::Postgres,
                &error,
            ),
            Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable),
        );
        writer.rollback().await.unwrap();
        holder.rollback().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_RBAC_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_cascade_upgrade_prelocks_rbac_children_and_preserves_operation_receipts() {
        let db = Database::connect(std::env::var("RUSTOK_RBAC_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DatabaseBackend::Postgres);
        let schema = format!("rbac_tenant_cascade_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();

        let setup = tx(&db, &schema).await;
        setup.execute_unprepared(&format!(
            "CREATE TABLE tenants (id UUID PRIMARY KEY);
             CREATE TABLE users (id UUID PRIMARY KEY, tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE, UNIQUE(tenant_id,id));
             CREATE TABLE roles (
                 id UUID PRIMARY KEY, tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
                 slug TEXT NOT NULL, is_system BOOLEAN NOT NULL, UNIQUE(tenant_id,id)
             );
             CREATE TABLE permissions (
                 id UUID PRIMARY KEY, tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
                 resource TEXT, action TEXT
             );
             CREATE TABLE user_roles (
                 id UUID PRIMARY KEY, user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                 role_id UUID NOT NULL REFERENCES roles(id) ON DELETE CASCADE
             );
             CREATE TABLE role_permissions (
                 id UUID PRIMARY KEY, role_id UUID NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
                 permission_id UUID NOT NULL REFERENCES permissions(id) ON DELETE CASCADE
             );
             CREATE TABLE rbac_artifact_role_permissions (
                 tenant_id UUID NOT NULL, role_id UUID NOT NULL, artifact_permission_id UUID NOT NULL,
                 permission_scope_key TEXT NOT NULL, granted_by_actor_id UUID NOT NULL,
                 UNIQUE (tenant_id,role_id,artifact_permission_id),
                 FOREIGN KEY (tenant_id,role_id) REFERENCES roles(tenant_id,id) ON DELETE RESTRICT,
                 FOREIGN KEY (tenant_id,granted_by_actor_id) REFERENCES users(tenant_id,id) ON DELETE RESTRICT
             );
             CREATE TABLE rbac_artifact_role_permission_operations (
                 id UUID PRIMARY KEY, tenant_id UUID NOT NULL, idempotency_key TEXT NOT NULL,
                 role_id UUID NOT NULL, actor_id UUID NOT NULL,
                 CONSTRAINT fk_rbac_artifact_operation_role FOREIGN KEY (tenant_id,role_id) REFERENCES roles(tenant_id,id) ON DELETE RESTRICT,
                 CONSTRAINT fk_rbac_artifact_operation_actor FOREIGN KEY (tenant_id,actor_id) REFERENCES users(tenant_id,id) ON DELETE RESTRICT
             );
             CREATE TABLE rbac_artifact_operation_witnesses (
                 tenant_id UUID NOT NULL, idempotency_key TEXT NOT NULL,
                 PRIMARY KEY (tenant_id,idempotency_key)
             );
             CREATE TABLE rbac_invalidation_state (
                 scope TEXT PRIMARY KEY, generation BIGINT NOT NULL,
                 updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             INSERT INTO rbac_invalidation_state VALUES ('permissions',0,CURRENT_TIMESTAMP);
             INSERT INTO tenants VALUES ('{T}'), ('{OTHER_TENANT}'), ('{SUPERADMIN_TENANT}');
             INSERT INTO users VALUES ('{U}','{T}'), ('{OTHER_USER}','{OTHER_TENANT}');
             INSERT INTO roles VALUES
                 ('{R}','{T}','editor',FALSE),
                 ('{OTHER_ROLE}','{OTHER_TENANT}','reader',FALSE),
                 ('{SUPERADMIN_ROLE}','{SUPERADMIN_TENANT}','super_admin',TRUE);
             INSERT INTO permissions VALUES ('{P}','{T}','posts','write'), ('{OTHER_PERMISSION}','{OTHER_TENANT}','posts','read');
             INSERT INTO user_roles VALUES ('{M}','{U}','{R}'), ('{OTHER_MEMBERSHIP}','{OTHER_USER}','{OTHER_ROLE}');
             INSERT INTO role_permissions VALUES ('{G}','{R}','{P}'), ('{OTHER_GRANT}','{OTHER_ROLE}','{OTHER_PERMISSION}');
             INSERT INTO rbac_artifact_role_permission_operations VALUES ('{OPERATION}','{OTHER_TENANT}','operation-1','{OTHER_ROLE}','{OTHER_USER}');
             INSERT INTO rbac_artifact_operation_witnesses VALUES ('{OTHER_TENANT}','operation-1');"
        ))
        .await
        .unwrap();
        crate::m20261127_000207_couple_static_relation_generation::Migration
            .up(&SchemaManager::new(&setup))
            .await
            .unwrap();
        crate::m20261128_000004_fence_rbac_static_parent_cascades::Migration
            .up(&SchemaManager::new(&setup))
            .await
            .unwrap();
        Migration.up(&SchemaManager::new(&setup)).await.unwrap();
        // Simulate a database whose journal already contains the original
        // migration and whose installed function still uses the retired columns.
        let legacy = POSTGRES_CASCADE_FUNCTION
            .replace(
                "ORDER BY artifact_permission_id",
                "ORDER BY installation_id, permission_key",
            )
            .replace(
                "ORDER BY role_id, artifact_permission_id",
                "ORDER BY role_id, installation_id, permission_key",
            );
        setup.execute_unprepared(&legacy).await.unwrap();
        setup.commit().await.unwrap();

        let upgrade = tx(&db, &schema).await;
        crate::m20261210_000002_refresh_rbac_parent_cascade_function::Migration
            .up(&SchemaManager::new(&upgrade))
            .await
            .unwrap();
        upgrade.commit().await.unwrap();

        let delete_tenant = format!("DELETE FROM tenants WHERE id = '{T}'");
        for lock in [
            format!("SELECT id FROM users WHERE id = '{U}' FOR UPDATE"),
            format!("SELECT id FROM roles WHERE id = '{R}' FOR UPDATE"),
            format!("SELECT id FROM permissions WHERE id = '{P}' FOR UPDATE"),
            format!("SELECT id FROM user_roles WHERE id = '{M}' FOR UPDATE"),
            format!("SELECT id FROM role_permissions WHERE id = '{G}' FOR UPDATE"),
        ] {
            reject_busy(&db, &schema, &lock, &delete_tenant).await;
        }
        reject_busy(
            &db,
            &schema,
            "LOCK TABLE user_roles IN SHARE MODE",
            &delete_tenant,
        )
        .await;

        // Active artifact grants are not FK cascades and must be explicitly
        // revoked before either role or tenant deletion can proceed.
        let writer = tx(&db, &schema).await;
        writer
            .execute_unprepared(&format!(
                "INSERT INTO rbac_artifact_role_permissions
             VALUES ('{T}','{R}','80000000-0000-0000-0000-000000000001','platform','{U}')"
            ))
            .await
            .unwrap();
        writer.commit().await.unwrap();
        reject_busy(
            &db,
            &schema,
            &format!(
                "SELECT role_id FROM rbac_artifact_role_permissions WHERE tenant_id = '{T}' AND role_id = '{R}' FOR UPDATE"
            ),
            &delete_tenant,
        )
        .await;
        reject_busy(
            &db,
            &schema,
            "LOCK TABLE rbac_artifact_role_permissions IN SHARE MODE",
            &delete_tenant,
        )
        .await;
        let role_delete = format!("DELETE FROM roles WHERE id = '{R}'");
        let writer = tx(&db, &schema).await;
        let error = writer.execute_unprepared(&role_delete).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("RBAC role has active artifact grants")
        );
        writer.rollback().await.unwrap();
        let writer = tx(&db, &schema).await;
        let error = writer.execute_unprepared(&delete_tenant).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("RBAC tenant has active artifact grants")
        );
        writer.rollback().await.unwrap();
        let superadmin_delete = format!("DELETE FROM tenants WHERE id = '{SUPERADMIN_TENANT}'");
        let writer = tx(&db, &schema).await;
        assert!(writer.execute_unprepared(&superadmin_delete).await.is_err());
        writer.rollback().await.unwrap();

        let writer = tx(&db, &schema).await;
        let error = writer
            .execute_unprepared(&format!("DELETE FROM roles WHERE id = '{OTHER_ROLE}'"))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("fk_rbac_artifact_operation_role")
        );
        writer.rollback().await.unwrap();

        // Without live grants or retained receipts on these parents, static
        // relations are removed before the tenant's parents. Receipts and
        // witnesses in another tenant survive, without widening the fence.
        let holder = tx(&db, &schema).await;
        holder
            .execute_unprepared(&format!(
                "SELECT id FROM roles WHERE id = '{OTHER_ROLE}' FOR UPDATE"
            ))
            .await
            .unwrap();
        let writer = tx(&db, &schema).await;
        tokio::time::timeout(
            Duration::from_secs(3),
            writer.execute_unprepared(&format!(
                "DELETE FROM rbac_artifact_role_permissions WHERE tenant_id = '{T}' AND role_id = '{R}';
                 DELETE FROM tenants WHERE id = '{T}';"
            )),
        ).await.expect("unrelated tenant rows must not block deletion").unwrap();
        let generation = crate::flush_static_relation_invalidation_generation(&writer)
            .await
            .unwrap();
        assert_eq!(
            generation, 3,
            "one cutover plus two cascaded static relation deletes"
        );
        assert_eq!(
            value(&writer, "SELECT COUNT(*) AS value FROM user_roles").await,
            1
        );
        assert_eq!(
            value(&writer, "SELECT COUNT(*) AS value FROM role_permissions").await,
            1
        );
        assert_eq!(
            value(
                &writer,
                "SELECT COUNT(*) AS value FROM rbac_artifact_role_permission_operations"
            )
            .await,
            1
        );
        assert_eq!(
            value(
                &writer,
                "SELECT COUNT(*) AS value FROM rbac_artifact_operation_witnesses"
            )
            .await,
            1
        );
        assert_eq!(
            value(
                &writer,
                &format!("SELECT COUNT(*) AS value FROM roles WHERE id = '{OTHER_ROLE}'")
            )
            .await,
            1
        );
        assert_eq!(
            value(
                &writer,
                &format!("SELECT COUNT(*) AS value FROM roles WHERE id = '{SUPERADMIN_ROLE}'")
            )
            .await,
            1
        );
        writer.commit().await.unwrap();
        holder.rollback().await.unwrap();

        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn sqlite_tenant_and_role_cascades_do_not_orphan_artifact_grants() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "PRAGMA foreign_keys = ON;
             PRAGMA recursive_triggers = OFF;
             CREATE TABLE tenants (id TEXT PRIMARY KEY);
             CREATE TABLE users (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL REFERENCES tenants(id) ON DELETE CASCADE);
             CREATE TABLE roles (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL REFERENCES tenants(id) ON DELETE CASCADE, slug TEXT NOT NULL, is_system BOOLEAN NOT NULL);
             CREATE TABLE permissions (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL REFERENCES tenants(id) ON DELETE CASCADE);
             CREATE TABLE user_roles (id TEXT PRIMARY KEY, user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE, role_id TEXT NOT NULL REFERENCES roles(id) ON DELETE CASCADE);
             CREATE TABLE role_permissions (id TEXT PRIMARY KEY, role_id TEXT NOT NULL REFERENCES roles(id) ON DELETE CASCADE, permission_id TEXT NOT NULL REFERENCES permissions(id) ON DELETE CASCADE);
             CREATE TABLE rbac_artifact_role_permissions (tenant_id TEXT NOT NULL, role_id TEXT NOT NULL, installation_id TEXT NOT NULL, permission_key TEXT NOT NULL, granted_by_actor_id TEXT NOT NULL);
             CREATE TABLE rbac_artifact_role_permission_operations (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, idempotency_key TEXT NOT NULL, role_id TEXT NOT NULL, actor_id TEXT NOT NULL);
             CREATE TABLE rbac_artifact_operation_witnesses (tenant_id TEXT NOT NULL, idempotency_key TEXT NOT NULL, PRIMARY KEY (tenant_id,idempotency_key));
             CREATE TABLE rbac_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
             INSERT INTO rbac_invalidation_state VALUES ('permissions',0,CURRENT_TIMESTAMP);
             INSERT INTO tenants VALUES ('t'), ('admin-tenant');
             INSERT INTO users VALUES ('u','t');
             INSERT INTO roles VALUES ('r','t','editor',0), ('admin-role','admin-tenant','super_admin',1);
             INSERT INTO permissions VALUES ('p','t');
             INSERT INTO user_roles VALUES ('m','u','r');
             INSERT INTO role_permissions VALUES ('g','r','p');
             INSERT INTO rbac_artifact_role_permissions VALUES ('t','r','installation','posts:publish','u');
             INSERT INTO rbac_artifact_role_permission_operations VALUES ('o','t','operation-1','r','u');
             INSERT INTO rbac_artifact_operation_witnesses VALUES ('t','operation-1');"
        ).await.unwrap();
        crate::m20261127_000207_couple_static_relation_generation::Migration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        // SQLite reparses all trigger bodies during ALTER TABLE, even on an
        // unrelated table. Correlated DELETE target aliases fail that reparse.
        db.execute_unprepared(
            "CREATE TABLE schema_reparse_probe (id TEXT PRIMARY KEY);
             ALTER TABLE schema_reparse_probe RENAME TO schema_reparse_probe_renamed;",
        )
        .await
        .unwrap();

        assert!(
            db.execute_unprepared("DELETE FROM roles WHERE id = 'r'")
                .await
                .is_err()
        );
        assert!(
            db.execute_unprepared("DELETE FROM tenants WHERE id = 't'")
                .await
                .is_err()
        );
        assert!(
            db.execute_unprepared("DELETE FROM tenants WHERE id = 'admin-tenant'")
                .await
                .is_err()
        );
        db.execute_unprepared("DELETE FROM rbac_artifact_role_permissions WHERE tenant_id = 't'; DELETE FROM tenants WHERE id = 't';").await.unwrap();
        assert_eq!(
            value_sqlite(&db, "SELECT COUNT(*) AS count FROM users").await,
            0
        );
        assert_eq!(
            value_sqlite(&db, "SELECT COUNT(*) AS count FROM roles WHERE id = 'r'").await,
            0
        );
        assert_eq!(
            value_sqlite(
                &db,
                "SELECT COUNT(*) AS count FROM roles WHERE id = 'admin-role'"
            )
            .await,
            1
        );
        assert_eq!(
            value_sqlite(&db, "SELECT COUNT(*) AS count FROM user_roles").await,
            0
        );
        assert_eq!(
            value_sqlite(&db, "SELECT COUNT(*) AS count FROM role_permissions").await,
            0
        );
        assert_eq!(value_sqlite(&db, "SELECT generation AS count FROM rbac_invalidation_state WHERE scope = 'permissions'").await, 3);
        assert_eq!(
            value_sqlite(
                &db,
                "SELECT COUNT(*) AS count FROM rbac_artifact_role_permission_operations"
            )
            .await,
            1
        );
        assert_eq!(
            value_sqlite(
                &db,
                "SELECT COUNT(*) AS count FROM rbac_artifact_operation_witnesses"
            )
            .await,
            1
        );
    }

    async fn value_sqlite(db: &DatabaseConnection, sql: &str) -> i64 {
        db.query_one_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            sql.to_owned(),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "count")
        .unwrap()
    }
}
