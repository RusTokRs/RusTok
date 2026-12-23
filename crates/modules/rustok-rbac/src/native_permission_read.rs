use rustok_rbac_ports::NativePermissionKey;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, Statement};
use uuid::Uuid;

/// Observe an exact native key on a live tenant membership. This is a storage
/// primitive, not a complete authorization decision. The host must hold the
/// original direct credential, effective module policy and actor role fences
/// in this transaction before calling it. Never expose it as a user lookup.
pub async fn native_role_permission_granted_on(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    user_id: Uuid,
    key: &NativePermissionKey,
) -> Result<bool, DbErr> {
    if tenant_id.is_nil() || user_id.is_nil() {
        return Ok(false);
    }
    let backend = tx.get_database_backend();
    if backend == DbBackend::Postgres {
        tx.execute_unprepared("LOCK TABLE tenants, users, roles, user_roles, rbac_native_role_permissions IN ACCESS SHARE MODE NOWAIT").await?;
        let row = tx
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT current_setting('transaction_isolation') = 'read committed'
                 AND NOT row_security_active('tenants'::regclass)
                 AND NOT row_security_active('users'::regclass)
                 AND NOT row_security_active('roles'::regclass)
                 AND NOT row_security_active('user_roles'::regclass)
                 AND NOT row_security_active('rbac_native_role_permissions'::regclass) AS complete",
            ))
            .await?
            .ok_or_else(|| DbErr::Custom("native grant visibility unavailable".into()))?;
        if !row.try_get::<bool>("", "complete")? {
            return Err(DbErr::Custom("native grant visibility incomplete".into()));
        }
    } else if backend != DbBackend::Sqlite {
        return Err(DbErr::Custom("unsupported native RBAC database".into()));
    }
    let (tenant, user, permission) = match backend {
        DbBackend::Postgres => ("$1", "$2", "$3"),
        _ => ("?1", "?2", "?3"),
    };
    Ok(tx
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            format!(
                "SELECT 1 FROM users u
             JOIN tenants t ON t.id = u.tenant_id
             JOIN user_roles m ON m.user_id = u.id
             JOIN roles r ON r.id = m.role_id AND r.tenant_id = u.tenant_id
             JOIN rbac_native_role_permissions g ON g.role_id = r.id AND g.tenant_id = r.tenant_id
             WHERE u.tenant_id = {tenant} AND u.id = {user} AND u.status = 'active' AND t.is_active = TRUE
               AND g.permission_key = {permission}
             LIMIT 1"
            ),
            [
                tenant_id.into(),
                user_id.into(),
                key.as_str().to_owned().into(),
            ],
        ))
        .await?
        .is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::MigrationSource;
    use sea_orm::{Database, TransactionTrait};
    use sea_orm_migration::SchemaManager;

    fn sql(tx: &DatabaseTransaction, query: &str, params: Vec<sea_orm::Value>) -> Statement {
        let backend = tx.get_database_backend();
        let mut index = 0;
        let query = query
            .chars()
            .map(|character| {
                if character != '?' {
                    return character.to_string();
                }
                index += 1;
                if backend == DbBackend::Postgres {
                    format!("${index}")
                } else {
                    format!("?{index}")
                }
            })
            .collect::<String>();
        Statement::from_sql_and_values(backend, query, params)
    }

    async fn exercise(tx: &DatabaseTransaction) {
        let identity = if tx.get_database_backend() == DbBackend::Postgres {
            "UUID"
        } else {
            "TEXT"
        };
        for statement in [
            format!("CREATE TABLE tenants (id {identity} PRIMARY KEY, is_active BOOLEAN NOT NULL)"),
            format!(
                "CREATE TABLE roles (tenant_id {identity} NOT NULL, id {identity} PRIMARY KEY, UNIQUE(tenant_id, id))"
            ),
            format!(
                "CREATE TABLE users (tenant_id {identity} NOT NULL, id {identity} PRIMARY KEY, status TEXT NOT NULL)"
            ),
            format!(
                "CREATE TABLE user_roles (user_id {identity} NOT NULL, role_id {identity} NOT NULL)"
            ),
        ] {
            tx.execute_unprepared(&statement).await.unwrap();
        }
        crate::RbacModule
            .migrations()
            .into_iter()
            .find(|migration| {
                migration.name() == "m20261214_900001_create_rbac_native_role_permissions"
            })
            .unwrap()
            .up(&SchemaManager::new(tx))
            .await
            .unwrap();
        let tenant = Uuid::new_v4();
        let other = Uuid::new_v4();
        let user = Uuid::new_v4();
        let external_user = Uuid::new_v4();
        let role = Uuid::new_v4();
        let approve: NativePermissionKey = "native:partner_reports:approve".parse().unwrap();
        let export: NativePermissionKey = "native:partner_reports:export".parse().unwrap();
        for (query, values) in [
            ("INSERT INTO tenants VALUES (?, TRUE)", vec![tenant.into()]),
            ("INSERT INTO tenants VALUES (?, TRUE)", vec![other.into()]),
            (
                "INSERT INTO roles VALUES (?, ?)",
                vec![tenant.into(), role.into()],
            ),
            (
                "INSERT INTO users VALUES (?, ?, 'active')",
                vec![tenant.into(), user.into()],
            ),
            (
                "INSERT INTO users VALUES (?, ?, 'active')",
                vec![other.into(), external_user.into()],
            ),
            (
                "INSERT INTO user_roles VALUES (?, ?)",
                vec![user.into(), role.into()],
            ),
            // Even if the fixture lacks the production membership trigger,
            // a foreign membership cannot produce an effective grant.
            (
                "INSERT INTO user_roles VALUES (?, ?)",
                vec![external_user.into(), role.into()],
            ),
        ] {
            tx.execute_raw(sql(tx, query, values)).await.unwrap();
        }
        assert!(
            !native_role_permission_granted_on(tx, tenant, user, &approve)
                .await
                .unwrap()
        );
        tx.execute_raw(sql(tx,
            "INSERT INTO rbac_native_role_permissions (tenant_id, role_id, permission_key) VALUES (?, ?, ?)",
            vec![tenant.into(), role.into(), approve.as_str().to_string().into()],
        )).await.unwrap();
        assert!(
            native_role_permission_granted_on(tx, tenant, user, &approve)
                .await
                .unwrap()
        );
        assert!(
            !native_role_permission_granted_on(tx, tenant, user, &export)
                .await
                .unwrap()
        );
        assert!(
            !native_role_permission_granted_on(tx, other, external_user, &approve)
                .await
                .unwrap()
        );
        assert!(
            !native_role_permission_granted_on(tx, tenant, external_user, &approve)
                .await
                .unwrap()
        );
        tx.execute_raw(sql(
            tx,
            "UPDATE users SET status = 'inactive' WHERE id = ?",
            vec![user.into()],
        ))
        .await
        .unwrap();
        assert!(
            !native_role_permission_granted_on(tx, tenant, user, &approve)
                .await
                .unwrap()
        );
        tx.execute_raw(sql(
            tx,
            "UPDATE users SET status = 'active' WHERE id = ?",
            vec![user.into()],
        ))
        .await
        .unwrap();
        tx.execute_raw(sql(
            tx,
            "UPDATE tenants SET is_active = FALSE WHERE id = ?",
            vec![tenant.into()],
        ))
        .await
        .unwrap();
        assert!(
            !native_role_permission_granted_on(tx, tenant, user, &approve)
                .await
                .unwrap()
        );
        tx.execute_raw(sql(
            tx,
            "UPDATE tenants SET is_active = TRUE WHERE id = ?",
            vec![tenant.into()],
        ))
        .await
        .unwrap();
        assert!(
            native_role_permission_granted_on(tx, tenant, user, &approve)
                .await
                .unwrap()
        );
        tx.execute_unprepared("DELETE FROM rbac_native_role_permissions")
            .await
            .unwrap();
        assert!(
            !native_role_permission_granted_on(tx, tenant, user, &approve)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn exact_native_grant_read_uses_sqlite() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tx = db.begin().await.unwrap();
        exercise(&tx).await;
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL database"]
    async fn exact_native_grant_read_uses_postgres() {
        let url = std::env::var("RUSTOK_NATIVE_GRANT_TEST_DATABASE_URL").unwrap();
        let db = Database::connect(&url).await.unwrap();
        let tx = db.begin().await.unwrap();
        let schema = format!("native_grant_read_{}", Uuid::new_v4().simple());
        tx.execute_unprepared(&format!(
            "CREATE SCHEMA {schema}; SET LOCAL search_path = {schema}"
        ))
        .await
        .unwrap();
        exercise(&tx).await;
        tx.rollback().await.unwrap();
    }
}
