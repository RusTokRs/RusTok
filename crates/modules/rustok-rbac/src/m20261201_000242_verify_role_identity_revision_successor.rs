//! Bind role identity changes to the exact durable grant revision successor.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE OR REPLACE FUNCTION rbac_guard_role_revision() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.id IS DISTINCT FROM OLD.id OR NEW.grant_revision IS NULL
       OR NEW.grant_revision < OLD.grant_revision THEN
        RAISE EXCEPTION 'RBAC role identity or revision regression' USING ERRCODE = '23514';
    END IF;
    IF ROW(NEW.tenant_id, NEW.slug, NEW.is_system)
       IS DISTINCT FROM ROW(OLD.tenant_id, OLD.slug, OLD.is_system) THEN
        IF NEW.grant_revision IS DISTINCT FROM OLD.grant_revision THEN
            RAISE EXCEPTION 'RBAC role identity change cannot supply a revision' USING ERRCODE = '23514';
        END IF;
        IF OLD.grant_revision < 0 OR OLD.grant_revision = 9223372036854775807 THEN
            RAISE EXCEPTION 'RBAC role identity revision invalid or exhausted' USING ERRCODE = '23514';
        END IF;
        NEW.grant_revision := OLD.grant_revision + 1;
    END IF;
    RETURN NEW;
END; $$;

CREATE FUNCTION rbac_verify_role_identity_revision() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    -- The outer UPDATE owns the row and its table write mode. No new
    -- authority parent or global generation fence is acquired here.
    IF row_security_active('roles'::regclass) THEN
        RAISE EXCEPTION 'RBAC role identity visibility incomplete' USING ERRCODE = '42501';
    END IF;
    IF OLD.grant_revision < 0 OR OLD.grant_revision = 9223372036854775807 THEN
        RAISE EXCEPTION 'RBAC role identity revision invalid or exhausted' USING ERRCODE = '23514';
    END IF;
    IF NEW.grant_revision IS DISTINCT FROM OLD.grant_revision + 1
       OR NOT EXISTS (
          SELECT 1 FROM roles WHERE id = NEW.id
            AND grant_revision = OLD.grant_revision + 1
            AND tenant_id IS NOT DISTINCT FROM NEW.tenant_id
            AND slug IS NOT DISTINCT FROM NEW.slug
            AND is_system IS NOT DISTINCT FROM NEW.is_system
       ) THEN
        RAISE EXCEPTION 'RBAC role identity exact successor mismatch' USING ERRCODE = '23514';
    END IF;
    RETURN NULL;
END; $$;
CREATE TRIGGER zz_rbac_role_identity_revision_verify
AFTER UPDATE ON roles FOR EACH ROW
WHEN (ROW(NEW.tenant_id, NEW.slug, NEW.is_system)
      IS DISTINCT FROM ROW(OLD.tenant_id, OLD.slug, OLD.is_system))
EXECUTE FUNCTION rbac_verify_role_identity_revision();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER rbac_role_identity_revision_admission
BEFORE UPDATE ON roles
WHEN NEW.tenant_id IS NOT OLD.tenant_id OR NEW.slug IS NOT OLD.slug
  OR NEW.is_system IS NOT OLD.is_system
BEGIN
    SELECT RAISE(ABORT, 'RBAC role identity change cannot supply a revision')
      WHERE NEW.grant_revision IS NOT OLD.grant_revision;
    SELECT RAISE(ABORT, 'RBAC role identity revision invalid or exhausted')
      WHERE typeof(OLD.grant_revision) <> 'integer' OR OLD.grant_revision < 0
         OR OLD.grant_revision = 9223372036854775807;
END;
DROP TRIGGER rbac_role_identity_change;
CREATE TRIGGER rbac_role_identity_change
AFTER UPDATE ON roles
WHEN NEW.tenant_id IS NOT OLD.tenant_id OR NEW.slug IS NOT OLD.slug
  OR NEW.is_system IS NOT OLD.is_system
BEGIN
    -- Reuse the exact-successor command view from migration 000241.
    -- The old identity revision, not caller-supplied NEW, is authoritative.
    INSERT INTO rbac_grant_revision_step(owner_id, successor)
      VALUES (NEW.id, OLD.grant_revision + 1);
    SELECT RAISE(ABORT, 'RBAC role identity exact successor mismatch')
      WHERE NOT EXISTS (
        SELECT 1 FROM roles WHERE id = NEW.id
          AND typeof(grant_revision) = 'integer'
          AND grant_revision = OLD.grant_revision + 1
          AND tenant_id IS NEW.tenant_id AND slug IS NEW.slug
          AND is_system IS NEW.is_system
      );
END;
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
                db.execute_unprepared("LOCK TABLE roles IN SHARE ROW EXCLUSIVE MODE NOWAIT")
                    .await?;
                db.execute_unprepared(POSTGRES).await?;
            }
            DatabaseBackend::Sqlite => {
                db.execute_unprepared("UPDATE roles SET grant_revision = grant_revision WHERE 0")
                    .await?;
                db.execute_unprepared(SQLITE).await?;
            }
            _ => {
                return Err(DbErr::Migration(
                    "unsupported RBAC role identity revision backend".into(),
                ));
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "exact RBAC role identity revision coupling cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, DatabaseConnection, DatabaseTransaction, Statement, TransactionTrait};

    const ROLE: &str = "00000000-0000-0000-0000-000000000001";
    const TENANT: &str = "00000000-0000-0000-0000-000000000002";
    const OTHER: &str = "00000000-0000-0000-0000-000000000003";

    async fn setup(tx: &DatabaseTransaction) {
        let ty = if tx.get_database_backend() == DatabaseBackend::Postgres {
            "UUID"
        } else {
            "TEXT"
        };
        tx.execute_unprepared(&format!(
            "CREATE TABLE users (id {ty} PRIMARY KEY, tenant_id {ty} NOT NULL);
             CREATE TABLE roles (id {ty} PRIMARY KEY, tenant_id {ty} NOT NULL, slug TEXT NOT NULL, is_system BOOLEAN NOT NULL, name TEXT NOT NULL);
             CREATE TABLE permissions (id {ty} PRIMARY KEY, tenant_id {ty} NOT NULL, resource TEXT NOT NULL, action TEXT NOT NULL);
             CREATE TABLE user_roles (id {ty} PRIMARY KEY, user_id {ty} NOT NULL, role_id {ty} NOT NULL);
             CREATE TABLE role_permissions (id {ty} PRIMARY KEY, role_id {ty} NOT NULL, permission_id {ty} NOT NULL);
             CREATE TABLE rbac_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL, updated_at TIMESTAMP NOT NULL);
             INSERT INTO rbac_invalidation_state VALUES ('permissions', 0, CURRENT_TIMESTAMP);
             INSERT INTO roles VALUES ('{ROLE}','{TENANT}','editor',FALSE,'Editor');"
        )).await.unwrap();
        let manager = SchemaManager::new(tx);
        crate::m20261127_000001_create_rbac_membership_revision::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::m20261127_000003_create_rbac_role_grant_revision::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::m20261127_000207_couple_static_relation_generation::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::m20261201_000241_verify_static_relation_revision_successors::Migration
            .up(&manager)
            .await
            .unwrap();
        Migration.up(&manager).await.unwrap();
    }

    async fn state(db: &impl ConnectionTrait) -> (String, i64, u64) {
        let row = db
            .query_one_raw(Statement::from_string(
                db.get_database_backend(),
                format!("SELECT slug, grant_revision FROM roles WHERE id = '{ROLE}'"),
            ))
            .await
            .unwrap()
            .unwrap();
        (
            row.try_get("", "slug").unwrap(),
            row.try_get("", "grant_revision").unwrap(),
            crate::read_permission_invalidation_generation(db)
                .await
                .unwrap(),
        )
    }

    async fn normal_changes(db: &impl ConnectionTrait) {
        // Metadata and exact identity replay are not authority changes.
        db.execute_unprepared("UPDATE roles SET name = 'Edited', slug = slug")
            .await
            .unwrap();
        assert_eq!(state(db).await.1, 0);
        // All three identity fields participate, including ABA.
        db.execute_unprepared(&format!(
            "UPDATE roles SET slug = 'author';
             UPDATE roles SET slug = 'editor';
             UPDATE roles SET is_system = TRUE;
             UPDATE roles SET tenant_id = '{OTHER}';"
        ))
        .await
        .unwrap();
        assert_eq!(state(db).await.1, 4);
    }

    #[tokio::test]
    async fn sqlite_role_identity_requires_exact_revision_and_rolls_back() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tx = db.begin().await.unwrap();
        setup(&tx).await;
        tx.commit().await.unwrap();
        let initial = state(&db).await;
        for trigger in [
            "CREATE TRIGGER break_revision BEFORE UPDATE OF grant_revision ON roles BEGIN SELECT RAISE(IGNORE); END",
            "CREATE TRIGGER break_revision AFTER UPDATE OF grant_revision ON roles WHEN NEW.grant_revision = OLD.grant_revision + 1 BEGIN UPDATE roles SET grant_revision = NEW.grant_revision + 2 WHERE id = NEW.id; END",
        ] {
            db.execute_unprepared(trigger).await.unwrap();
            assert!(
                db.execute_unprepared("UPDATE roles SET slug = 'author'")
                    .await
                    .is_err()
            );
            assert_eq!(state(&db).await, initial);
            db.execute_unprepared("DROP TRIGGER break_revision")
                .await
                .unwrap();
        }
        assert!(
            db.execute_unprepared("UPDATE roles SET slug = 'author', grant_revision = 10")
                .await
                .is_err()
        );
        assert_eq!(state(&db).await, initial);
        normal_changes(&db).await;
        assert_eq!(state(&db).await.2, initial.2 + 4);
        db.execute_unprepared("UPDATE roles SET grant_revision = 9223372036854775807")
            .await
            .unwrap();
        let exhausted = state(&db).await;
        assert!(
            db.execute_unprepared("UPDATE roles SET slug = 'author'")
                .await
                .is_err()
        );
        assert_eq!(state(&db).await, exhausted);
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

    #[tokio::test]
    #[ignore = "requires RUSTOK_RBAC_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_role_identity_rejects_rewritten_revision() {
        let db = Database::connect(std::env::var("RUSTOK_RBAC_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let schema = format!("rbac_role_identity_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let tx = pg_tx(&db, &schema).await;
        setup(&tx).await;
        tx.commit().await.unwrap();

        let tx = pg_tx(&db, &schema).await;
        let initial = state(&tx).await;
        tx.rollback().await.unwrap();
        for trigger in [
            "CREATE FUNCTION break_revision() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.grant_revision := OLD.grant_revision; RETURN NEW; END; $$;
             CREATE TRIGGER z_break_revision BEFORE UPDATE ON roles FOR EACH ROW EXECUTE FUNCTION break_revision()",
            "CREATE FUNCTION break_revision() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN UPDATE roles SET grant_revision = NEW.grant_revision + 2 WHERE id = NEW.id; RETURN NULL; END; $$;
             CREATE TRIGGER a_break_revision AFTER UPDATE ON roles FOR EACH ROW WHEN (NEW.slug IS DISTINCT FROM OLD.slug) EXECUTE FUNCTION break_revision()",
        ] {
            let tx = pg_tx(&db, &schema).await;
            tx.execute_unprepared(trigger).await.unwrap();
            let err = tx.execute_unprepared("UPDATE roles SET slug = 'author'").await.unwrap_err();
            assert!(err.to_string().contains("exact successor mismatch"), "{err}");
            tx.rollback().await.unwrap();
            let tx = pg_tx(&db, &schema).await;
            assert_eq!(state(&tx).await, initial);
            tx.rollback().await.unwrap();
        }

        let tx = pg_tx(&db, &schema).await;
        assert!(
            tx.execute_unprepared("UPDATE roles SET slug = 'author', grant_revision = 10")
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        let tx = pg_tx(&db, &schema).await;
        normal_changes(&tx).await;
        tx.commit().await.unwrap();
        let tx = pg_tx(&db, &schema).await;
        assert_eq!(state(&tx).await.2, initial.2 + 4);
        tx.execute_unprepared("UPDATE roles SET grant_revision = 9223372036854775807")
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let tx = pg_tx(&db, &schema).await;
        let exhausted = state(&tx).await;
        assert!(
            tx.execute_unprepared("UPDATE roles SET slug = 'author'")
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        let tx = pg_tx(&db, &schema).await;
        assert_eq!(state(&tx).await, exhausted);
        tx.rollback().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
