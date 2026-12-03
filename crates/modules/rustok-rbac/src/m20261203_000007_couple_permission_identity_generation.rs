//! Permission identity changes alter the meaning of existing role grants and
//! must advance the durable permission invalidation watermark in the same tx.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE CONSTRAINT TRIGGER rbac_static_permission_identity_generation
AFTER UPDATE ON permissions
DEFERRABLE INITIALLY DEFERRED
FOR EACH ROW
WHEN (ROW(NEW.tenant_id, NEW.resource, NEW.action)
      IS DISTINCT FROM ROW(OLD.tenant_id, OLD.resource, OLD.action))
EXECUTE FUNCTION rbac_advance_static_relation_generation();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER rbac_static_permission_identity_generation
AFTER UPDATE ON permissions
WHEN NEW.tenant_id IS NOT OLD.tenant_id
  OR NEW.resource IS NOT OLD.resource
  OR NEW.action IS NOT OLD.action
BEGIN
    SELECT RAISE(ABORT, 'RBAC invalidation watermark missing, invalid or exhausted')
        WHERE NOT EXISTS (
            SELECT 1 FROM rbac_invalidation_state
            WHERE scope = 'permissions'
              AND typeof(generation) = 'integer'
              AND generation >= 0
              AND generation < 9223372036854775807
        );
    UPDATE rbac_invalidation_state
       SET generation = generation + 1, updated_at = CURRENT_TIMESTAMP
     WHERE scope = 'permissions';
    SELECT RAISE(ABORT, 'RBAC invalidation watermark update failed')
        WHERE changes() <> 1;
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
                manager.get_connection().execute_unprepared(POSTGRES).await?;
                Ok(())
            }
            DatabaseBackend::Sqlite => {
                manager.get_connection().execute_unprepared(SQLITE).await?;
                Ok(())
            }
            _ => Err(DbErr::Migration(
                "unsupported RBAC permission identity generation backend".into(),
            )),
        }
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "RBAC permission identity generation cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::{
        Database, DatabaseConnection, DatabaseTransaction, IsolationLevel, TransactionTrait,
    };
    use uuid::Uuid;

    async fn setup(db: &impl ConnectionTrait) {
        db.execute_unprepared(
            "CREATE TABLE users (id TEXT PRIMARY KEY);
             CREATE TABLE roles (
                 id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, slug TEXT NOT NULL,
                 is_system BOOLEAN NOT NULL, name TEXT
             );
             CREATE TABLE permissions (
                 id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, resource TEXT NOT NULL,
                 action TEXT NOT NULL, description TEXT
             );
             CREATE TABLE user_roles (
                 id TEXT PRIMARY KEY, user_id TEXT NOT NULL, role_id TEXT NOT NULL
             );
             CREATE TABLE role_permissions (
                 id TEXT PRIMARY KEY, role_id TEXT NOT NULL, permission_id TEXT NOT NULL
             );
             CREATE TABLE rbac_invalidation_state (
                 scope TEXT PRIMARY KEY, generation BIGINT NOT NULL,
                 updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             INSERT INTO users VALUES ('u');
             INSERT INTO roles VALUES ('r', 't', 'editor', FALSE, 'Editor');
             INSERT INTO permissions VALUES
                 ('p', 't', 'posts', 'read', NULL),
                 ('q', 't', 'posts', 'write', NULL);
             INSERT INTO rbac_invalidation_state (scope, generation)
                 VALUES ('permissions', 0);",
        )
        .await
        .unwrap();
    }

    async fn tx(db: &DatabaseConnection, schema: &str) -> DatabaseTransaction {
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

    async fn generation(db: &DatabaseConnection, schema: &str) -> u64 {
        let reader = tx(db, schema).await;
        let generation = crate::read_permission_invalidation_generation(&reader)
            .await
            .unwrap();
        reader.rollback().await.unwrap();
        generation
    }

    #[tokio::test]
    async fn sqlite_permission_identity_updates_advance_generation_atomically() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        setup(&db).await;

        let tx = db.begin().await.unwrap();
        crate::m20261127_000207_couple_static_relation_generation::Migration
            .up(&SchemaManager::new(&tx))
            .await
            .unwrap();
        Migration.up(&SchemaManager::new(&tx)).await.unwrap();
        tx.commit().await.unwrap();

        let initial = crate::read_permission_invalidation_generation(&db)
            .await
            .unwrap();
        assert_eq!(initial, 1, "static relation cutover advances once");

        db.execute_unprepared(
            "UPDATE permissions SET description = 'display-only' WHERE id = 'p';
             UPDATE permissions SET resource = resource, action = action WHERE id = 'q';",
        )
        .await
        .unwrap();
        assert_eq!(
            crate::read_permission_invalidation_generation(&db)
                .await
                .unwrap(),
            initial,
            "display-only and identity no-op updates do not invalidate grants"
        );

        db.execute_unprepared(
            "UPDATE permissions SET resource = 'articles', action = 'publish' WHERE id = 'p'",
        )
        .await
        .unwrap();
        assert_eq!(
            crate::read_permission_invalidation_generation(&db)
                .await
                .unwrap(),
            initial + 1,
            "one changed permission identity advances the watermark once"
        );

        let rollback = db.begin().await.unwrap();
        rollback
            .execute_unprepared("UPDATE permissions SET action = 'moderate' WHERE id = 'q'")
            .await
            .unwrap();
        assert_eq!(
            crate::read_permission_invalidation_generation(&rollback)
                .await
                .unwrap(),
            initial + 2
        );
        rollback.rollback().await.unwrap();
        assert_eq!(
            crate::read_permission_invalidation_generation(&db)
                .await
                .unwrap(),
            initial + 1,
            "permission identity and watermark roll back together"
        );

        db.execute_unprepared(
            "CREATE TRIGGER suppress_watermark_update BEFORE UPDATE ON rbac_invalidation_state
             BEGIN SELECT RAISE(IGNORE); END",
        )
        .await
        .unwrap();
        let error = db
            .execute_unprepared(
                "UPDATE permissions SET action = 'delete' WHERE id = 'q'",
            )
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("RBAC invalidation watermark update failed"),
            "{error}"
        );
        assert_eq!(
            crate::read_permission_invalidation_generation(&db)
                .await
                .unwrap(),
            initial + 1
        );
        let row = db
            .query_one_raw(sea_orm_migration::sea_orm::Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT action FROM permissions WHERE id = 'q'",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<String>("", "action").unwrap(), "write");
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_RBAC_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_permission_identity_generation_is_deferred_and_nonwaiting() {
        let db = Database::connect(std::env::var("RUSTOK_RBAC_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DatabaseBackend::Postgres);
        let schema = format!("rbac_permission_generation_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();

        let setup_tx = tx(&db, &schema).await;
        setup(&setup_tx).await;
        crate::m20261127_000207_couple_static_relation_generation::Migration
            .up(&SchemaManager::new(&setup_tx))
            .await
            .unwrap();
        Migration.up(&SchemaManager::new(&setup_tx)).await.unwrap();
        setup_tx.commit().await.unwrap();

        let initial = generation(&db, &schema).await;
        let metadata = tx(&db, &schema).await;
        metadata
            .execute_unprepared("UPDATE permissions SET description = 'display-only' WHERE id = 'p'")
            .await
            .unwrap();
        metadata.commit().await.unwrap();
        assert_eq!(
            generation(&db, &schema).await,
            initial,
            "description-only edits do not change effective permissions"
        );

        let writer = tx(&db, &schema).await;
        writer
            .execute_unprepared("UPDATE permissions SET resource = 'articles', action = 'publish' WHERE id = 'p'")
            .await
            .unwrap();
        assert_eq!(
            crate::read_permission_invalidation_generation(&writer)
                .await
                .unwrap(),
            initial,
            "PostgreSQL defers the recovery watermark until the transaction tail"
        );
        assert_eq!(
            crate::flush_static_relation_invalidation_generation(&writer)
                .await
                .unwrap(),
            initial + 1
        );
        writer.commit().await.unwrap();
        assert_eq!(
            generation(&db, &schema).await,
            initial + 1
        );

        let holder = tx(&db, &schema).await;
        let reserved = crate::reserve_permission_invalidation_generation(&holder)
            .await
            .unwrap();
        let contender = tx(&db, &schema).await;
        contender
            .execute_unprepared("UPDATE permissions SET action = 'moderate' WHERE id = 'q'")
            .await
            .unwrap();
        let error = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            crate::flush_static_relation_invalidation_generation(&contender),
        )
        .await
        .expect("permission generation tail must not wait")
        .unwrap_err();
        assert!(
            matches!(
                error,
                crate::RbacInvalidationGenerationError::Database(ref error)
                    if rustok_core::resilience::retry::PostgresTransactionConflict::classify(
                        DatabaseBackend::Postgres,
                        error,
                    ) == Some(
                        rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable
                    )
            ),
            "{error}"
        );
        contender.rollback().await.unwrap();
        holder.rollback().await.unwrap();

        let rollback = tx(&db, &schema).await;
        rollback
            .execute_unprepared("UPDATE permissions SET action = 'moderate' WHERE id = 'q'")
            .await
            .unwrap();
        crate::flush_static_relation_invalidation_generation(&rollback)
            .await
            .unwrap();
        rollback.rollback().await.unwrap();
        assert_eq!(
            generation(&db, &schema).await,
            reserved - 1,
            "rolled-back permission identity does not advance the durable watermark"
        );

        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
