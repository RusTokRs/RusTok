//! Prevent direct SQL from replacing RBAC parent identities or bypassing role lifecycle rules.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE FUNCTION rbac_guard_role_natural_identity_insert() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF row_security_active('roles'::regclass) THEN
        RAISE EXCEPTION 'RBAC role identity visibility incomplete' USING ERRCODE = '42501';
    END IF;
    IF lower(NEW.slug) = 'super_admin'
       AND (NEW.slug <> 'super_admin' OR NEW.is_system IS NOT TRUE) THEN
        RAISE EXCEPTION 'RBAC super administrator identity is reserved' USING ERRCODE = '23514';
    END IF;
    IF EXISTS (
        SELECT 1 FROM roles
        WHERE tenant_id = NEW.tenant_id AND slug = NEW.slug
          AND id IS DISTINCT FROM NEW.id
    ) THEN
        -- Bootstrap uses INSERT .. ON CONFLICT DO NOTHING and then reads the
        -- winner. Returning NULL also prevents a raw conflict-upsert from
        -- replacing the row's permanent UUID.
        RETURN NULL;
    END IF;
    RETURN NEW;
END; $$;

CREATE FUNCTION rbac_guard_permission_natural_identity_insert() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF row_security_active('permissions'::regclass) THEN
        RAISE EXCEPTION 'RBAC permission identity visibility incomplete' USING ERRCODE = '42501';
    END IF;
    IF EXISTS (
        SELECT 1 FROM permissions
        WHERE tenant_id = NEW.tenant_id
          AND resource = NEW.resource AND action = NEW.action
          AND id IS DISTINCT FROM NEW.id
    ) THEN
        RETURN NULL;
    END IF;
    RETURN NEW;
END; $$;

CREATE FUNCTION rbac_guard_role_lifecycle() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' THEN
        IF NEW.is_system IS DISTINCT FROM OLD.is_system THEN
            RAISE EXCEPTION 'RBAC role system identity is immutable' USING ERRCODE = '23514';
        END IF;
        IF OLD.is_system IS TRUE
           AND ROW(NEW.tenant_id, NEW.slug) IS DISTINCT FROM ROW(OLD.tenant_id, OLD.slug) THEN
            RAISE EXCEPTION 'RBAC system role identity is immutable' USING ERRCODE = '23514';
        END IF;
        IF lower(NEW.slug) = 'super_admin' AND NEW.slug IS DISTINCT FROM OLD.slug THEN
            RAISE EXCEPTION 'RBAC super administrator identity is reserved' USING ERRCODE = '23514';
        END IF;
        IF ROW(NEW.tenant_id, NEW.slug) IS DISTINCT FROM ROW(OLD.tenant_id, OLD.slug) THEN
            IF row_security_active('roles'::regclass) THEN
                RAISE EXCEPTION 'RBAC role identity visibility incomplete' USING ERRCODE = '42501';
            END IF;
            IF EXISTS (
                SELECT 1 FROM roles
                WHERE tenant_id = NEW.tenant_id AND slug = NEW.slug
                  AND id IS DISTINCT FROM OLD.id
            ) THEN
                RAISE EXCEPTION 'RBAC role natural identity collision' USING ERRCODE = '23505';
            END IF;
        END IF;
        RETURN NEW;
    ELSIF TG_OP = 'DELETE' THEN
        IF lower(OLD.slug) = 'super_admin' THEN
            RAISE EXCEPTION 'RBAC super administrator role cannot be deleted' USING ERRCODE = '23514';
        END IF;
        IF row_security_active('roles'::regclass)
           OR row_security_active('user_roles'::regclass) THEN
            RAISE EXCEPTION 'RBAC role membership visibility incomplete' USING ERRCODE = '42501';
        END IF;
        IF EXISTS (SELECT 1 FROM user_roles WHERE role_id = OLD.id) THEN
            RAISE EXCEPTION 'RBAC assigned role cannot be deleted' USING ERRCODE = '23514';
        END IF;
        RETURN OLD;
    END IF;
    RETURN NULL;
END; $$;

CREATE TRIGGER rbac_role_natural_identity_insert
BEFORE INSERT ON roles FOR EACH ROW
EXECUTE FUNCTION rbac_guard_role_natural_identity_insert();
CREATE TRIGGER rbac_permission_natural_identity_insert
BEFORE INSERT ON permissions FOR EACH ROW
EXECUTE FUNCTION rbac_guard_permission_natural_identity_insert();

-- PostgreSQL orders same-kind triggers by name. This guard deliberately runs
-- after rbac_role_static_cascade_fence, which locks the complete membership
-- set and surviving revision owners before this final deletion predicate.
CREATE TRIGGER zz_rbac_role_lifecycle_guard
BEFORE UPDATE OR DELETE ON roles FOR EACH ROW
EXECUTE FUNCTION rbac_guard_role_lifecycle();

CREATE FUNCTION rbac_reject_static_parent_truncate() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'RBAC static parent history requires row-level mutation' USING ERRCODE = '23514';
    RETURN NULL;
END; $$;
CREATE TRIGGER zz_rbac_role_no_truncate
BEFORE TRUNCATE ON roles FOR EACH STATEMENT
EXECUTE FUNCTION rbac_reject_static_parent_truncate();
CREATE TRIGGER zz_rbac_permission_no_truncate
BEFORE TRUNCATE ON permissions FOR EACH STATEMENT
EXECUTE FUNCTION rbac_reject_static_parent_truncate();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER rbac_role_natural_identity_insert
BEFORE INSERT ON roles
BEGIN
    SELECT RAISE(ABORT, 'RBAC role system flag must be boolean')
      WHERE NEW.is_system IS NOT 0 AND NEW.is_system IS NOT 1;
    SELECT RAISE(ABORT, 'RBAC super administrator identity is reserved')
      WHERE lower(NEW.slug) = 'super_admin'
        AND (NEW.slug <> 'super_admin' OR NEW.is_system IS NOT 1);
    -- Explicit ABORT overrides the caller's REPLACE/IGNORE policy and rolls
    -- back the entire multi-row statement before any parent can be deleted.
    SELECT RAISE(ABORT, 'RBAC role natural identity already exists')
      WHERE EXISTS (
        SELECT 1 FROM roles
        WHERE tenant_id IS NEW.tenant_id AND slug IS NEW.slug
          AND id IS NOT NEW.id
      );
END;

CREATE TRIGGER rbac_permission_natural_identity_insert
BEFORE INSERT ON permissions
WHEN EXISTS (
    SELECT 1 FROM permissions
    WHERE tenant_id IS NEW.tenant_id
      AND resource IS NEW.resource AND action IS NEW.action
      AND id IS NOT NEW.id
)
BEGIN
    SELECT RAISE(ABORT, 'RBAC permission natural identity already exists');
END;

CREATE TRIGGER rbac_role_lifecycle_update
BEFORE UPDATE ON roles
BEGIN
    SELECT RAISE(ABORT, 'RBAC role system flag must be boolean')
      WHERE NEW.is_system IS NOT 0 AND NEW.is_system IS NOT 1;
    SELECT RAISE(ABORT, 'RBAC role system identity is immutable')
      WHERE NEW.is_system IS NOT OLD.is_system;
    SELECT RAISE(ABORT, 'RBAC system role identity is immutable')
      WHERE OLD.is_system IS 1
        AND (NEW.tenant_id IS NOT OLD.tenant_id OR NEW.slug IS NOT OLD.slug);
    SELECT RAISE(ABORT, 'RBAC super administrator identity is reserved')
      WHERE lower(NEW.slug) = 'super_admin' AND NEW.slug IS NOT OLD.slug;
    SELECT RAISE(ABORT, 'RBAC role natural identity collision')
      WHERE EXISTS (
        SELECT 1 FROM roles
        WHERE tenant_id IS NEW.tenant_id AND slug IS NEW.slug
          AND id IS NOT OLD.id
      );
END;

CREATE TRIGGER rbac_role_lifecycle_delete
BEFORE DELETE ON roles
BEGIN
    SELECT RAISE(ABORT, 'RBAC super administrator role cannot be deleted')
      WHERE lower(OLD.slug) = 'super_admin';
    SELECT RAISE(ABORT, 'RBAC assigned role cannot be deleted')
      WHERE EXISTS (SELECT 1 FROM user_roles WHERE role_id = OLD.id);
END;
"#;

async fn validate_existing_identity(
    db: &impl ConnectionTrait,
    backend: DatabaseBackend,
) -> Result<(), DbErr> {
    let sql = match backend {
        DatabaseBackend::Postgres => {
            "SELECT COUNT(*) AS invalid_count FROM roles WHERE lower(slug) = 'super_admin' AND (slug <> 'super_admin' OR is_system IS NOT TRUE)"
        }
        DatabaseBackend::Sqlite => {
            "SELECT COUNT(*) AS invalid_count FROM roles WHERE (is_system IS NOT 0 AND is_system IS NOT 1) OR (lower(slug) = 'super_admin' AND (slug <> 'super_admin' OR is_system IS NOT 1))"
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported RBAC parent identity backend".into(),
            ));
        }
    };
    let row = db
        .query_one_raw(Statement::from_string(backend, sql.to_owned()))
        .await?
        .ok_or_else(|| DbErr::Migration("RBAC role identity preflight returned no row".into()))?;
    let invalid_count: i64 = row.try_get("", "invalid_count")?;
    if invalid_count != 0 {
        return Err(DbErr::Migration(
            "RBAC cutover found an invalid system flag or noncanonical super_admin role".into(),
        ));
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
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(
                    "LOCK TABLE roles, permissions, user_roles, role_permissions IN SHARE ROW EXCLUSIVE MODE NOWAIT;
                     DO $$ BEGIN
                       IF row_security_active('roles'::regclass)
                          OR row_security_active('permissions'::regclass) THEN
                         RAISE EXCEPTION 'RBAC parent identity cutover visibility incomplete' USING ERRCODE = '42501';
                       END IF;
                     END $$;"
                ).await?;
                validate_existing_identity(db, DatabaseBackend::Postgres).await?;
                db.execute_unprepared(POSTGRES).await?;
            }
            DatabaseBackend::Sqlite => {
                // Reserve the single writer before validating and installing
                // the guards; a concurrent DML writer cannot cross cutover.
                db.execute_unprepared("UPDATE roles SET id = id WHERE 0")
                    .await?;
                validate_existing_identity(db, DatabaseBackend::Sqlite).await?;
                db.execute_unprepared(SQLITE).await?;
            }
            _ => {
                return Err(DbErr::Migration(
                    "unsupported RBAC parent identity backend".into(),
                ));
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "RBAC parent identity and role lifecycle guards cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, DatabaseConnection, DatabaseTransaction, TransactionTrait};

    const TENANT: &str = "10000000-0000-0000-0000-000000000001";
    const OTHER: &str = "10000000-0000-0000-0000-000000000002";
    const SUPER: &str = "20000000-0000-0000-0000-000000000001";
    const EDITOR: &str = "20000000-0000-0000-0000-000000000002";
    const ADMIN: &str = "20000000-0000-0000-0000-000000000003";
    const CUSTOM: &str = "20000000-0000-0000-0000-000000000004";
    const PERMISSION: &str = "30000000-0000-0000-0000-000000000001";
    const MEMBERSHIP: &str = "40000000-0000-0000-0000-000000000001";
    const GRANT: &str = "50000000-0000-0000-0000-000000000001";

    async fn sqlite_db() -> DatabaseConnection {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "PRAGMA foreign_keys = ON;
             PRAGMA recursive_triggers = OFF;
             CREATE TABLE roles (
                 id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, name TEXT NOT NULL,
                 slug TEXT NOT NULL, is_system BOOLEAN NOT NULL, UNIQUE(tenant_id, slug)
             );
             CREATE TABLE permissions (
                 id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, resource TEXT NOT NULL,
                 action TEXT NOT NULL, UNIQUE(tenant_id, resource, action)
             );
             CREATE TABLE user_roles (
                 id TEXT PRIMARY KEY, user_id TEXT NOT NULL,
                 role_id TEXT NOT NULL REFERENCES roles(id) ON DELETE CASCADE
             );
             CREATE TABLE role_permissions (
                 id TEXT PRIMARY KEY,
                 role_id TEXT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
                 permission_id TEXT NOT NULL REFERENCES permissions(id) ON DELETE CASCADE
             );",
        )
        .await
        .unwrap();
        db.execute_unprepared(&format!(
            "INSERT INTO roles VALUES
                ('{SUPER}','{TENANT}','Super Admin','super_admin',1),
                ('{EDITOR}','{TENANT}','Editor','editor',0),
                ('{ADMIN}','{TENANT}','Admin','admin',1),
                ('{CUSTOM}','{TENANT}','Custom','custom',0);
             INSERT INTO permissions VALUES ('{PERMISSION}','{TENANT}','posts','read');
             INSERT INTO user_roles VALUES ('{MEMBERSHIP}','user','{EDITOR}');
             INSERT INTO role_permissions VALUES ('{GRANT}','{EDITOR}','{PERMISSION}');"
        ))
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        Migration.up(&SchemaManager::new(&tx)).await.unwrap();
        tx.commit().await.unwrap();
        db
    }

    async fn count(db: &impl ConnectionTrait, sql: &str) -> i64 {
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

    #[tokio::test]
    async fn sqlite_parent_replacement_and_role_deletion_preserve_authority() {
        let db = sqlite_db().await;

        assert!(
            db.execute_unprepared("DELETE FROM roles WHERE slug = 'super_admin'")
                .await
                .is_err()
        );
        assert!(
            db.execute_unprepared("UPDATE roles SET slug = 'renamed' WHERE slug = 'super_admin'")
                .await
                .is_err()
        );
        assert!(
            db.execute_unprepared(
                "UPDATE roles SET tenant_id = 'other' WHERE slug = 'super_admin'"
            )
            .await
            .is_err()
        );
        assert!(
            db.execute_unprepared("UPDATE roles SET is_system = 0 WHERE slug = 'super_admin'")
                .await
                .is_err()
        );
        assert!(
            db.execute_unprepared("UPDATE roles SET is_system = 1 WHERE slug = 'custom'")
                .await
                .is_err()
        );
        assert!(db.execute_unprepared(&format!(
            "INSERT INTO roles VALUES ('invalid-flag','{TENANT}','Invalid','invalid_flag','true')"
        )).await.is_err());
        assert!(
            db.execute_unprepared("UPDATE roles SET slug = 'super_admin' WHERE slug = 'custom'")
                .await
                .is_err()
        );
        assert!(
            db.execute_unprepared(
                "UPDATE OR REPLACE roles SET slug = 'admin' WHERE slug = 'custom'"
            )
            .await
            .is_err()
        );

        assert!(db.execute_unprepared(&format!(
            "INSERT OR REPLACE INTO roles VALUES ('replacement','{TENANT}','Replacement','super_admin',1)"
        )).await.is_err());
        assert!(db.execute_unprepared(&format!(
            "INSERT OR REPLACE INTO roles VALUES ('replacement-editor','{TENANT}','Replacement','editor',0)"
        )).await.is_err());
        // A conflict late in a multi-row REPLACE aborts the whole statement;
        // it must not leave the earlier valid row partially inserted.
        assert!(
            db.execute_unprepared(&format!(
                "INSERT OR REPLACE INTO roles VALUES
                ('batch-before','{TENANT}','Batch before','batch_before',0),
                ('replacement-editor','{TENANT}','Replacement','editor',0)"
            ))
            .await
            .is_err()
        );
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) AS count FROM roles WHERE slug = 'batch_before'"
            )
            .await,
            0
        );
        assert_eq!(
            count(
                &db,
                &format!("SELECT COUNT(*) AS count FROM roles WHERE id = '{SUPER}'")
            )
            .await,
            1
        );
        assert_eq!(
            count(
                &db,
                &format!("SELECT COUNT(*) AS count FROM roles WHERE id = '{EDITOR}'")
            )
            .await,
            1
        );
        assert_eq!(
            count(
                &db,
                &format!("SELECT COUNT(*) AS count FROM user_roles WHERE role_id = '{EDITOR}'")
            )
            .await,
            1
        );

        assert!(db.execute_unprepared(&format!(
            "INSERT OR REPLACE INTO permissions VALUES ('replacement-permission','{TENANT}','posts','read')"
        )).await.is_err());
        assert_eq!(
            count(
                &db,
                &format!("SELECT COUNT(*) AS count FROM permissions WHERE id = '{PERMISSION}'")
            )
            .await,
            1
        );
        assert_eq!(
            count(
                &db,
                &format!("SELECT COUNT(*) AS count FROM role_permissions WHERE id = '{GRANT}'")
            )
            .await,
            1
        );

        assert!(
            db.execute_unprepared("DELETE FROM roles WHERE slug = 'editor'")
                .await
                .is_err()
        );
        db.execute_unprepared(&format!("DELETE FROM user_roles WHERE id = '{MEMBERSHIP}'"))
            .await
            .unwrap();
        db.execute_unprepared(&format!("DELETE FROM roles WHERE id = '{EDITOR}'"))
            .await
            .unwrap();
        assert_eq!(
            count(
                &db,
                &format!("SELECT COUNT(*) AS count FROM role_permissions WHERE id = '{GRANT}'")
            )
            .await,
            0
        );

        db.execute_unprepared("UPDATE roles SET name = 'Updated' WHERE slug = 'super_admin'")
            .await
            .unwrap();
        db.execute_unprepared("UPDATE roles SET slug = 'custom-renamed' WHERE slug = 'custom'")
            .await
            .unwrap();
        db.execute_unprepared("DELETE FROM roles WHERE slug = 'admin'")
            .await
            .unwrap();
    }

    async fn pg_tx(db: &DatabaseConnection, schema: &str) -> DatabaseTransaction {
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared(&format!(
            "SET LOCAL search_path TO {schema}; SET LOCAL statement_timeout = '3s'"
        ))
        .await
        .unwrap();
        tx
    }

    async fn reject_pg(db: &DatabaseConnection, schema: &str, sql: &str) {
        let tx = pg_tx(db, schema).await;
        assert!(tx.execute_unprepared(sql).await.is_err(), "{sql}");
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_RBAC_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_parent_replacement_and_role_deletion_preserve_authority() {
        let db = Database::connect(std::env::var("RUSTOK_RBAC_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DatabaseBackend::Postgres);
        let schema = format!("rbac_parent_identity_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let setup = pg_tx(&db, &schema).await;
        setup
            .execute_unprepared(&format!(
                "CREATE TABLE roles (
                id UUID PRIMARY KEY, tenant_id UUID NOT NULL, name TEXT NOT NULL,
                slug TEXT NOT NULL, is_system BOOLEAN NOT NULL, UNIQUE(tenant_id, slug)
             );
             CREATE TABLE permissions (
                id UUID PRIMARY KEY, tenant_id UUID NOT NULL, resource TEXT NOT NULL,
                action TEXT NOT NULL, UNIQUE(tenant_id, resource, action)
             );
             CREATE TABLE user_roles (
                id UUID PRIMARY KEY, user_id UUID NOT NULL,
                role_id UUID NOT NULL REFERENCES roles(id) ON DELETE CASCADE
             );
             CREATE TABLE role_permissions (
                id UUID PRIMARY KEY, role_id UUID NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
                permission_id UUID NOT NULL REFERENCES permissions(id) ON DELETE CASCADE
             );
             INSERT INTO roles VALUES
                ('{SUPER}','{TENANT}','Super Admin','super_admin',TRUE),
                ('{EDITOR}','{TENANT}','Editor','editor',FALSE),
                ('{ADMIN}','{TENANT}','Admin','admin',TRUE),
                ('{CUSTOM}','{TENANT}','Custom','custom',FALSE);
             INSERT INTO permissions VALUES ('{PERMISSION}','{TENANT}','posts','read');
             INSERT INTO user_roles VALUES ('{MEMBERSHIP}','{OTHER}','{EDITOR}');
             INSERT INTO role_permissions VALUES ('{GRANT}','{EDITOR}','{PERMISSION}');"
            ))
            .await
            .unwrap();
        Migration.up(&SchemaManager::new(&setup)).await.unwrap();
        setup.commit().await.unwrap();

        reject_pg(
            &db,
            &schema,
            &format!("DELETE FROM roles WHERE id = '{SUPER}'"),
        )
        .await;
        reject_pg(
            &db,
            &schema,
            &format!("DELETE FROM roles WHERE id = '{EDITOR}'"),
        )
        .await;
        reject_pg(
            &db,
            &schema,
            &format!("UPDATE roles SET slug = 'renamed' WHERE id = '{SUPER}'"),
        )
        .await;
        reject_pg(
            &db,
            &schema,
            &format!("UPDATE roles SET is_system = FALSE WHERE id = '{SUPER}'"),
        )
        .await;
        reject_pg(
            &db,
            &schema,
            &format!("UPDATE roles SET is_system = TRUE WHERE id = '{CUSTOM}'"),
        )
        .await;
        reject_pg(
            &db,
            &schema,
            &format!("UPDATE roles SET slug = 'super_admin' WHERE id = '{CUSTOM}'"),
        )
        .await;
        reject_pg(
            &db,
            &schema,
            &format!("UPDATE roles SET slug = 'admin' WHERE id = '{EDITOR}'"),
        )
        .await;
        reject_pg(&db, &schema, "TRUNCATE roles CASCADE").await;

        let tx = pg_tx(&db, &schema).await;
        let role_insert = tx
            .execute_unprepared(&format!(
                "INSERT INTO roles VALUES ('{OTHER}','{TENANT}','Replacement','super_admin',TRUE)"
            ))
            .await
            .unwrap();
        assert_eq!(role_insert.rows_affected(), 0);
        let permission_insert = tx
            .execute_unprepared(&format!(
                "INSERT INTO permissions VALUES ('{OTHER}','{TENANT}','posts','read')"
            ))
            .await
            .unwrap();
        assert_eq!(permission_insert.rows_affected(), 0);
        tx.commit().await.unwrap();

        let tx = pg_tx(&db, &schema).await;
        tx.execute_unprepared(&format!("DELETE FROM user_roles WHERE id = '{MEMBERSHIP}'"))
            .await
            .unwrap();
        tx.execute_unprepared(&format!("DELETE FROM roles WHERE id = '{EDITOR}'"))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
