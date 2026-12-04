//! Verify exact per-owner revision effects of static RBAC relation writes.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

// All identifiers are migration-owned, not supplied by a caller.
const OWNERS: &[(&str, &str, &str, &str, &str, &str)] = &[
    (
        "membership",
        "users",
        "rbac_membership_revision",
        "user_roles",
        "user_id",
        "role_id",
    ),
    (
        "grant",
        "roles",
        "grant_revision",
        "role_permissions",
        "role_id",
        "permission_id",
    ),
];

async fn install_postgres(db: &impl ConnectionTrait) -> Result<(), DbErr> {
    db.execute_unprepared(
        "LOCK TABLE users, roles, user_roles, role_permissions IN SHARE ROW EXCLUSIVE MODE NOWAIT",
    )
    .await?;
    for &(kind, table, revision, _, parent, other) in OWNERS {
        db.execute_unprepared(&format!(r#"
CREATE OR REPLACE FUNCTION rbac_advance_{kind}_revision() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    affected uuid[];
    owner_id uuid;
    predecessor bigint;
    successor bigint;
    returned bigint;
    persisted bigint;
BEGIN
    IF TG_OP = 'INSERT' THEN
        affected := ARRAY[NEW.{parent}];
    ELSIF TG_OP = 'DELETE' THEN
        affected := ARRAY[OLD.{parent}];
    ELSIF NEW.{parent} IS DISTINCT FROM OLD.{parent}
       OR NEW.{other} IS DISTINCT FROM OLD.{other} THEN
        affected := ARRAY[OLD.{parent}, NEW.{parent}];
    ELSE
        RETURN NULL;
    END IF;
    -- The BEFORE guard already holds the surviving parent fences.
    LOCK TABLE {table} IN ROW EXCLUSIVE MODE NOWAIT;
    IF row_security_active('{table}'::regclass) THEN
        RAISE EXCEPTION 'RBAC revision owner visibility incomplete' USING ERRCODE = '42501';
    END IF;
    FOR owner_id IN SELECT DISTINCT candidate FROM unnest(affected) AS ids(candidate) ORDER BY candidate LOOP
        SELECT {revision} INTO predecessor FROM {table}
          WHERE id = owner_id FOR NO KEY UPDATE NOWAIT;
        IF NOT FOUND THEN
            -- A deleted cascade parent has no surviving revision.
            IF TG_OP = 'DELETE' THEN CONTINUE; END IF;
            RAISE EXCEPTION 'RBAC revision owner missing' USING ERRCODE = '23503';
        END IF;
        IF predecessor IS NULL OR predecessor < 0 OR predecessor = 9223372036854775807 THEN
            RAISE EXCEPTION 'RBAC revision invalid or exhausted' USING ERRCODE = '23514';
        END IF;
        successor := predecessor + 1;
        UPDATE {table} SET {revision} = successor
          WHERE id = owner_id AND {revision} = predecessor
          RETURNING {revision} INTO returned;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'RBAC revision update failed' USING ERRCODE = '23514';
        END IF;
        SELECT {revision} INTO persisted FROM {table} WHERE id = owner_id;
        IF returned IS DISTINCT FROM successor OR persisted IS DISTINCT FROM successor THEN
            RAISE EXCEPTION 'RBAC revision exact successor mismatch' USING ERRCODE = '23514';
        END IF;
    END LOOP;
    RETURN NULL;
EXCEPTION WHEN lock_not_available THEN
    RAISE EXCEPTION 'RBAC revision owner fence busy' USING ERRCODE = '55P03';
END; $$;
"#)).await?;
    }
    Ok(())
}

async fn install_sqlite(db: &impl ConnectionTrait) -> Result<(), DbErr> {
    db.execute_unprepared(
        "UPDATE users SET rbac_membership_revision = rbac_membership_revision WHERE 0",
    )
    .await?;
    for &(kind, table, revision, relation, parent, other) in OWNERS {
        // Carry the expected successor across the UPDATE and its AFTER
        // triggers without introducing persistent staging or another counter.
        db.execute_unprepared(&format!(
            r#"
CREATE VIEW rbac_{kind}_revision_step AS
    SELECT NULL AS owner_id, CAST(NULL AS INTEGER) AS successor WHERE 0;
CREATE TRIGGER rbac_{kind}_revision_step_insert
INSTEAD OF INSERT ON rbac_{kind}_revision_step
BEGIN
    SELECT RAISE(ABORT, 'RBAC revision invalid or exhausted')
      WHERE typeof(NEW.successor) <> 'integer' OR NEW.successor < 1
        OR NOT EXISTS (SELECT 1 FROM {table} WHERE id = NEW.owner_id
            AND typeof({revision}) = 'integer' AND {revision} >= 0
            AND {revision} = NEW.successor - 1);
    UPDATE {table} SET {revision} = NEW.successor
      WHERE id = NEW.owner_id AND {revision} = NEW.successor - 1;
    SELECT RAISE(ABORT, 'RBAC revision update failed') WHERE changes() <> 1;
    SELECT RAISE(ABORT, 'RBAC revision exact successor mismatch')
      WHERE NOT EXISTS (SELECT 1 FROM {table} WHERE id = NEW.owner_id
            AND typeof({revision}) = 'integer' AND {revision} = NEW.successor);
END;
DROP TRIGGER rbac_{kind}_revision_insert;
DROP TRIGGER rbac_{kind}_revision_delete;
DROP TRIGGER rbac_{kind}_revision_update;
CREATE TRIGGER rbac_{kind}_revision_insert AFTER INSERT ON {relation}
BEGIN
    SELECT RAISE(ABORT, 'RBAC revision owner missing')
      WHERE NOT EXISTS (SELECT 1 FROM {table} WHERE id = NEW.{parent});
    INSERT INTO rbac_{kind}_revision_step(owner_id, successor)
      SELECT id, {revision} + 1 FROM {table} WHERE id = NEW.{parent};
END;
CREATE TRIGGER rbac_{kind}_revision_delete AFTER DELETE ON {relation}
BEGIN
    INSERT INTO rbac_{kind}_revision_step(owner_id, successor)
      SELECT id, {revision} + 1 FROM {table} WHERE id = OLD.{parent};
END;
CREATE TRIGGER rbac_{kind}_revision_update AFTER UPDATE ON {relation}
WHEN NEW.{parent} IS NOT OLD.{parent} OR NEW.{other} IS NOT OLD.{other}
BEGIN
    SELECT RAISE(ABORT, 'RBAC revision owner missing')
      WHERE NOT EXISTS (SELECT 1 FROM {table} WHERE id = OLD.{parent})
         OR NOT EXISTS (SELECT 1 FROM {table} WHERE id = NEW.{parent});
    INSERT INTO rbac_{kind}_revision_step(owner_id, successor)
      SELECT id, {revision} + 1 FROM {table}
      WHERE id = OLD.{parent} OR id = NEW.{parent} ORDER BY id;
END;
"#
        ))
        .await?;
    }
    Ok(())
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => install_postgres(manager.get_connection()).await,
            DatabaseBackend::Sqlite => install_sqlite(manager.get_connection()).await,
            _ => Err(DbErr::Migration("unsupported RBAC revision backend".into())),
        }
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "exact RBAC static relation revision coupling cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, DatabaseConnection, DatabaseTransaction, Statement, TransactionTrait};

    const U: &str = "00000000-0000-0000-0000-000000000001";
    const V: &str = "00000000-0000-0000-0000-000000000002";
    const R: &str = "00000000-0000-0000-0000-000000000003";
    const S: &str = "00000000-0000-0000-0000-000000000004";
    const P: &str = "00000000-0000-0000-0000-000000000005";
    const M: &str = "00000000-0000-0000-0000-000000000006";
    const G: &str = "00000000-0000-0000-0000-000000000007";
    const T: &str = "00000000-0000-0000-0000-000000000008";

    async fn setup(tx: &DatabaseTransaction) {
        let id_type = if tx.get_database_backend() == DatabaseBackend::Postgres {
            "UUID"
        } else {
            "TEXT"
        };
        tx.execute_unprepared(&format!(
            "CREATE TABLE users (id {id_type} PRIMARY KEY, tenant_id {id_type} NOT NULL);
             CREATE TABLE roles (id {id_type} PRIMARY KEY, tenant_id {id_type} NOT NULL, slug TEXT NOT NULL, is_system BOOLEAN NOT NULL);
             CREATE TABLE permissions (id {id_type} PRIMARY KEY, tenant_id {id_type} NOT NULL, resource TEXT NOT NULL, action TEXT NOT NULL);
             CREATE TABLE user_roles (id {id_type} PRIMARY KEY, user_id {id_type} NOT NULL REFERENCES users(id) ON DELETE CASCADE, role_id {id_type} NOT NULL REFERENCES roles(id) ON DELETE CASCADE);
             CREATE TABLE role_permissions (id {id_type} PRIMARY KEY, role_id {id_type} NOT NULL REFERENCES roles(id) ON DELETE CASCADE, permission_id {id_type} NOT NULL REFERENCES permissions(id) ON DELETE CASCADE);
             CREATE TABLE rbac_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL, updated_at TIMESTAMP NOT NULL);
             INSERT INTO rbac_invalidation_state VALUES ('permissions', 0, CURRENT_TIMESTAMP);
             INSERT INTO users VALUES ('{U}','{T}'),('{V}','{T}');
             INSERT INTO roles VALUES ('{R}','{T}','r',FALSE),('{S}','{T}','s',FALSE);
             INSERT INTO permissions VALUES ('{P}','{T}','posts','read');"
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
        Migration.up(&manager).await.unwrap();
    }

    async fn scalar(db: &impl ConnectionTrait, sql: String) -> i64 {
        db.query_one_raw(Statement::from_string(db.get_database_backend(), sql))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "value")
            .unwrap()
    }

    async fn revision(db: &impl ConnectionTrait, table: &str, column: &str, id: &str) -> i64 {
        scalar(
            db,
            format!("SELECT {column} AS value FROM {table} WHERE id = '{id}'"),
        )
        .await
    }

    async fn count(db: &impl ConnectionTrait, table: &str) -> i64 {
        scalar(db, format!("SELECT COUNT(*) AS value FROM {table}")).await
    }

    fn inserts() -> [(
        &'static str,
        &'static str,
        &'static str,
        String,
        &'static str,
    ); 2] {
        [
            (
                "users",
                "rbac_membership_revision",
                "user_roles",
                format!("INSERT INTO user_roles VALUES ('{M}','{U}','{R}')"),
                U,
            ),
            (
                "roles",
                "grant_revision",
                "role_permissions",
                format!("INSERT INTO role_permissions VALUES ('{G}','{R}','{P}')"),
                R,
            ),
        ]
    }

    #[tokio::test]
    async fn sqlite_relation_revisions_reject_suppressed_or_rewritten_effects() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("PRAGMA foreign_keys = ON")
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        setup(&tx).await;
        tx.commit().await.unwrap();

        for (table, column, relation, insert, id) in inserts() {
            let baseline = crate::read_permission_invalidation_generation(&db)
                .await
                .unwrap();
            for (trigger, error) in [
                (
                    format!(
                        "CREATE TRIGGER break_revision BEFORE UPDATE OF {column} ON {table} BEGIN SELECT RAISE(IGNORE); END"
                    ),
                    "revision update failed",
                ),
                (
                    format!(
                        "CREATE TRIGGER break_revision AFTER UPDATE OF {column} ON {table} WHEN NEW.{column} = OLD.{column} + 1 BEGIN UPDATE {table} SET {column} = NEW.{column} + 2 WHERE id = NEW.id; END"
                    ),
                    "exact successor mismatch",
                ),
            ] {
                db.execute_unprepared(&trigger).await.unwrap();
                let result = db.execute_unprepared(&insert).await.unwrap_err();
                assert!(result.to_string().contains(error), "{result}");
                assert_eq!(revision(&db, table, column, id).await, 0);
                assert_eq!(count(&db, relation).await, 0);
                assert_eq!(
                    crate::read_permission_invalidation_generation(&db)
                        .await
                        .unwrap(),
                    baseline
                );
                db.execute_unprepared("DROP TRIGGER break_revision")
                    .await
                    .unwrap();
            }
            db.execute_unprepared(&insert).await.unwrap();
            assert_eq!(revision(&db, table, column, id).await, 1);
            assert_eq!(
                crate::read_permission_invalidation_generation(&db)
                    .await
                    .unwrap(),
                baseline + 1
            );
        }

        db.execute_unprepared(&format!(
            "UPDATE user_roles SET user_id = '{V}' WHERE id = '{M}';
             UPDATE role_permissions SET role_id = '{S}' WHERE id = '{G}';
             UPDATE user_roles SET role_id = role_id;
             UPDATE role_permissions SET permission_id = permission_id;"
        ))
        .await
        .unwrap();
        assert_eq!(
            revision(&db, "users", "rbac_membership_revision", U).await,
            2
        );
        assert_eq!(
            revision(&db, "users", "rbac_membership_revision", V).await,
            1
        );
        assert_eq!(revision(&db, "roles", "grant_revision", R).await, 2);
        assert_eq!(revision(&db, "roles", "grant_revision", S).await, 1);

        // A failing second owner rolls back the first owner's increment too.
        db.execute_unprepared(&format!(
            "CREATE TRIGGER break_move BEFORE UPDATE OF rbac_membership_revision ON users
             WHEN NEW.id = '{V}' BEGIN SELECT RAISE(IGNORE); END"
        ))
        .await
        .unwrap();
        assert!(
            db.execute_unprepared(&format!(
                "UPDATE user_roles SET user_id = '{U}' WHERE id = '{M}'"
            ))
            .await
            .is_err()
        );
        assert_eq!(
            revision(&db, "users", "rbac_membership_revision", U).await,
            2
        );
        assert_eq!(
            revision(&db, "users", "rbac_membership_revision", V).await,
            1
        );
        db.execute_unprepared("DROP TRIGGER break_move")
            .await
            .unwrap();

        db.execute_unprepared(&format!(
            "DELETE FROM users WHERE id = '{V}'; DELETE FROM roles WHERE id = '{S}'"
        ))
        .await
        .unwrap();
        assert_eq!(count(&db, "user_roles").await, 0);
        assert_eq!(count(&db, "role_permissions").await, 0);
    }

    async fn postgres_tx(db: &DatabaseConnection, schema: &str) -> DatabaseTransaction {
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
    async fn postgres_relation_revisions_reject_suppressed_or_rewritten_effects() {
        let db = Database::connect(std::env::var("RUSTOK_RBAC_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let schema = format!("rbac_exact_revisions_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let tx = postgres_tx(&db, &schema).await;
        setup(&tx).await;
        tx.commit().await.unwrap();

        for (table, column, relation, insert, id) in inserts() {
            for (body, error) in [
                ("RETURN NULL;".to_owned(), "revision update failed"),
                (
                    format!("NEW.{column} := NEW.{column} + 2; RETURN NEW;"),
                    "exact successor mismatch",
                ),
            ] {
                let tx = postgres_tx(&db, &schema).await;
                tx.execute_unprepared(&format!(
                    "CREATE FUNCTION break_revision() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN {body} END; $$;
                     CREATE TRIGGER break_revision BEFORE UPDATE OF {column} ON {table}
                     FOR EACH ROW EXECUTE FUNCTION break_revision();"
                )).await.unwrap();
                let result = tx.execute_unprepared(&insert).await.unwrap_err();
                assert!(result.to_string().contains(error), "{result}");
                tx.rollback().await.unwrap();
                let tx = postgres_tx(&db, &schema).await;
                assert_eq!(revision(&tx, table, column, id).await, 0);
                assert_eq!(count(&tx, relation).await, 0);
                tx.rollback().await.unwrap();
            }
            let tx = postgres_tx(&db, &schema).await;
            tx.execute_unprepared(&insert).await.unwrap();
            assert_eq!(revision(&tx, table, column, id).await, 1);
            tx.commit().await.unwrap();
        }
        let tx = postgres_tx(&db, &schema).await;
        tx.execute_unprepared(&format!(
            "DELETE FROM users WHERE id = '{U}'; DELETE FROM roles WHERE id = '{R}'"
        ))
        .await
        .unwrap();
        assert_eq!(count(&tx, "user_roles").await, 0);
        assert_eq!(count(&tx, "role_permissions").await, 0);
        tx.commit().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
