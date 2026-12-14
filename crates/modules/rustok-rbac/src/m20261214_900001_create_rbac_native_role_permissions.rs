//! Reserve tenant-bound native role grants independently of static and artifact grants.

use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

pub(crate) const NAME: &str = "m20261214_900001_create_rbac_native_role_permissions";
const TABLE: &str = "rbac_native_role_permissions";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let (identity, timestamp) = match manager.get_database_backend() {
            DatabaseBackend::Postgres => ("UUID", "TIMESTAMPTZ"),
            DatabaseBackend::Sqlite => ("TEXT", "TEXT"),
            _ => return Err(DbErr::Migration("unsupported native RBAC database".into())),
        };
        db.execute_unprepared(&format!(
            "CREATE TABLE {TABLE} (
                tenant_id {identity} NOT NULL,
                role_id {identity} NOT NULL,
                permission_key VARCHAR(120) NOT NULL,
                granted_at {timestamp} NOT NULL DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (tenant_id, role_id, permission_key),
                CONSTRAINT fk_rbac_native_grant_role
                    FOREIGN KEY (tenant_id, role_id) REFERENCES roles (tenant_id, id)
                    ON UPDATE RESTRICT ON DELETE RESTRICT,
                CONSTRAINT ck_rbac_native_grant_key CHECK (
                    substr(permission_key, 1, 7) = 'native:'
                    AND length(permission_key) BETWEEN 10 AND 120
                )
            )",
        ))
        .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        match backend {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(&format!(
                    "LOCK TABLE {TABLE} IN ACCESS EXCLUSIVE MODE NOWAIT"
                ))
                .await?;
                let complete = db
                    .query_one_raw(Statement::from_string(
                        backend,
                        format!("SELECT NOT row_security_active('{TABLE}'::regclass) AS complete"),
                    ))
                    .await?
                    .ok_or_else(|| {
                        DbErr::Migration("native RBAC grant visibility unavailable".into())
                    })?;
                if !complete.try_get::<bool>("", "complete")? {
                    return Err(DbErr::Migration(
                        "native RBAC grant visibility incomplete".into(),
                    ));
                }
            }
            DatabaseBackend::Sqlite => {
                db.execute_unprepared(&format!("DELETE FROM {TABLE} WHERE 1 = 0"))
                    .await?;
            }
            _ => return Err(DbErr::Migration("unsupported native RBAC database".into())),
        }
        if db
            .query_one_raw(Statement::from_string(
                backend,
                format!("SELECT 1 FROM {TABLE} LIMIT 1"),
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "revoke all native grants before removing their schema".into(),
            ));
        }
        manager
            .drop_table(Table::drop().table(Alias::new(TABLE)).to_owned())
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        artifact_role_delegation_restrictions_on, ensure_role_artifact_delegation_on,
        ensure_user_artifact_management_on,
    };
    use rustok_api::{AuthPrincipalKind, Permission};
    use sea_orm_migration::sea_orm::{Database, DatabaseTransaction, TransactionTrait, Value};
    use uuid::Uuid;

    fn statement(tx: &DatabaseTransaction, sql: &str, values: Vec<Value>) -> Statement {
        let backend = tx.get_database_backend();
        let sql = if backend == DatabaseBackend::Postgres {
            let mut index = 0;
            sql.replace('?', "\0")
                .split('\0')
                .fold(String::new(), |mut out, part| {
                    if index > 0 {
                        out.push_str(&format!("${index}"));
                    }
                    out.push_str(part);
                    index += 1;
                    out
                })
        } else {
            sql.to_owned()
        };
        Statement::from_sql_and_values(backend, sql, values)
    }

    async fn exercise(tx: &DatabaseTransaction) {
        let id_type = match tx.get_database_backend() {
            DatabaseBackend::Postgres => "UUID",
            _ => "TEXT",
        };
        for sql in [
            format!(
                "CREATE TABLE roles (id {id_type} PRIMARY KEY, tenant_id {id_type} NOT NULL, slug TEXT NOT NULL, UNIQUE(tenant_id, id))"
            ),
            format!("CREATE TABLE users (id {id_type} PRIMARY KEY, tenant_id {id_type} NOT NULL)"),
            format!(
                "CREATE TABLE user_roles (user_id {id_type} NOT NULL, role_id {id_type} NOT NULL)"
            ),
            format!(
                "CREATE TABLE rbac_artifact_role_permissions (tenant_id {id_type} NOT NULL, role_id {id_type} NOT NULL)"
            ),
        ] {
            tx.execute_unprepared(&sql).await.unwrap();
        }
        let manager = SchemaManager::new(tx);
        Migration.up(&manager).await.unwrap();
        let tenant = Uuid::new_v4();
        let other = Uuid::new_v4();
        let user = Uuid::new_v4();
        let role = Uuid::new_v4();
        let other_role = Uuid::new_v4();
        for (owner, id) in [(tenant, role), (other, other_role)] {
            tx.execute_raw(statement(
                tx,
                "INSERT INTO roles VALUES (?, ?, 'reviewer')",
                vec![id.into(), owner.into()],
            ))
            .await
            .unwrap();
        }
        tx.execute_raw(statement(
            tx,
            "INSERT INTO users VALUES (?, ?)",
            vec![user.into(), tenant.into()],
        ))
        .await
        .unwrap();
        tx.execute_raw(statement(
            tx,
            "INSERT INTO user_roles VALUES (?, ?)",
            vec![user.into(), role.into()],
        ))
        .await
        .unwrap();

        // A role with no module grants remains an ordinary invitation target.
        ensure_role_artifact_delegation_on(tx, tenant, "reviewer", None, &[], &[])
            .await
            .unwrap();
        let invalid = tx.begin().await.unwrap();
        assert!(
            invalid
                .execute_raw(statement(
                    &invalid,
                    "INSERT INTO rbac_native_role_permissions (tenant_id, role_id, permission_key) VALUES (?, ?, 'native:partner_reports:approve')",
                    vec![tenant.into(), other_role.into()],
                ))
                .await
                .is_err()
        );
        invalid.rollback().await.unwrap();

        tx.execute_raw(statement(
            tx,
            "INSERT INTO rbac_native_role_permissions (tenant_id, role_id, permission_key) VALUES (?, ?, 'native:partner_reports:approve')",
            vec![tenant.into(), role.into()],
        ))
        .await
        .unwrap();
        assert!(
            ensure_role_artifact_delegation_on(tx, tenant, "reviewer", None, &[], &[])
                .await
                .is_err()
        );
        assert!(
            ensure_role_artifact_delegation_on(
                tx,
                tenant,
                "reviewer",
                Some(AuthPrincipalKind::DirectUser),
                &[Permission::USERS_MANAGE],
                &[Permission::USERS_MANAGE],
            )
            .await
            .is_err()
        );
        assert!(
            ensure_user_artifact_management_on(tx, tenant, user, None, &[], &[])
                .await
                .is_err()
        );
        ensure_role_artifact_delegation_on(
            tx,
            tenant,
            "reviewer",
            Some(AuthPrincipalKind::DirectUser),
            &[Permission::MODULES_MANAGE],
            &[Permission::MODULES_MANAGE],
        )
        .await
        .unwrap();
        ensure_role_artifact_delegation_on(tx, other, "reviewer", None, &[], &[])
            .await
            .unwrap();
        let (roles, protected) = artifact_role_delegation_restrictions_on(tx, tenant, Some(user))
            .await
            .unwrap();
        assert_eq!(roles, std::collections::HashSet::from([role]));
        assert!(protected);
        let (foreign_roles, protected) =
            artifact_role_delegation_restrictions_on(tx, other, Some(user))
                .await
                .unwrap();
        assert!(foreign_roles.is_empty());
        assert!(!protected);

        assert!(Migration.down(&manager).await.is_err());
        tx.execute_unprepared("DELETE FROM rbac_native_role_permissions")
            .await
            .unwrap();
        ensure_role_artifact_delegation_on(tx, tenant, "reviewer", None, &[], &[])
            .await
            .unwrap();
        Migration.down(&manager).await.unwrap();
    }

    #[tokio::test]
    async fn native_delegation_is_protected_in_sqlite() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("PRAGMA foreign_keys = ON")
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        exercise(&tx).await;
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL database"]
    async fn native_delegation_is_protected_in_postgres() {
        let url = std::env::var("RUSTOK_NATIVE_GRANT_TEST_DATABASE_URL")
            .expect("explicit disposable PostgreSQL URL required");
        let db = Database::connect(&url).await.unwrap();
        let tx = db.begin().await.unwrap();
        let schema = format!("native_delegation_{}", Uuid::new_v4().simple());
        tx.execute_unprepared(&format!(
            "CREATE SCHEMA {schema}; SET LOCAL search_path = {schema}"
        ))
        .await
        .unwrap();
        exercise(&tx).await;
        tx.rollback().await.unwrap();
    }
}
