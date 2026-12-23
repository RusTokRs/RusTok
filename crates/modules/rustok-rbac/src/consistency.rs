//! Owner-owned RBAC persistence consistency diagnostics.

use std::collections::HashSet;

use sea_orm::{
    AccessMode, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend,
    IsolationLevel, Statement, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::services::relation_permission_resolver::decode_permission;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct RbacConsistencyStats {
    pub users_without_roles_total: i64,
    pub orphan_user_roles_total: i64,
    pub orphan_role_permissions_total: i64,
    pub cross_tenant_user_roles_total: i64,
    pub cross_tenant_role_permissions_total: i64,
    pub reserved_role_slug_collisions_total: i64,
    pub system_roles_with_permission_drift_total: i64,
    pub missing_system_role_permissions_total: i64,
    pub extra_system_role_permissions_total: i64,
    /// Malformed static permission links across all roles, including custom roles.
    #[serde(default)]
    pub invalid_static_role_permission_links_total: i64,
}

pub async fn load_consistency_stats(
    db: &DatabaseConnection,
) -> Result<RbacConsistencyStats, sea_orm::DbErr> {
    let tx = match db.get_database_backend() {
        DbBackend::Postgres => {
            db.begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?
        }
        DbBackend::Sqlite => db.begin().await?,
        _ => {
            return Err(sea_orm::DbErr::Custom(
                "unsupported RBAC consistency backend".into(),
            ));
        }
    };
    let stats = load_consistency_stats_on(&tx).await?;
    tx.commit().await?;
    Ok(stats)
}

async fn load_consistency_stats_on(
    db: &DatabaseTransaction,
) -> Result<RbacConsistencyStats, sea_orm::DbErr> {
    let row = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT \
                (SELECT COUNT(*) FROM users u WHERE NOT EXISTS (SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id AND r.tenant_id = u.tenant_id WHERE ur.user_id = u.id)) AS users_without_roles_total, \
                (SELECT COUNT(*) FROM user_roles ur LEFT JOIN users u ON u.id = ur.user_id LEFT JOIN roles r ON r.id = ur.role_id WHERE u.id IS NULL OR r.id IS NULL) AS orphan_user_roles_total, \
                (SELECT COUNT(*) FROM role_permissions rp LEFT JOIN roles r ON r.id = rp.role_id LEFT JOIN permissions p ON p.id = rp.permission_id WHERE r.id IS NULL OR p.id IS NULL) AS orphan_role_permissions_total, \
                (SELECT COUNT(*) FROM user_roles ur JOIN users u ON u.id = ur.user_id JOIN roles r ON r.id = ur.role_id WHERE u.tenant_id <> r.tenant_id) AS cross_tenant_user_roles_total, \
                (SELECT COUNT(*) FROM role_permissions rp JOIN roles r ON r.id = rp.role_id JOIN permissions p ON p.id = rp.permission_id WHERE r.tenant_id <> p.tenant_id) AS cross_tenant_role_permissions_total, \
                (SELECT COUNT(*) FROM roles r WHERE r.slug IN ('super_admin', 'admin', 'manager', 'customer') AND r.is_system = FALSE) AS reserved_role_slug_collisions_total"
                .to_string(),
        ))
        .await?
        .ok_or_else(|| {
            sea_orm::DbErr::Custom("RBAC consistency stats query returned no rows".to_string())
        })?;
    let drift = load_permission_drift(db).await?;

    Ok(RbacConsistencyStats {
        users_without_roles_total: row.try_get("", "users_without_roles_total")?,
        orphan_user_roles_total: row.try_get("", "orphan_user_roles_total")?,
        orphan_role_permissions_total: row.try_get("", "orphan_role_permissions_total")?,
        cross_tenant_user_roles_total: row.try_get("", "cross_tenant_user_roles_total")?,
        cross_tenant_role_permissions_total: row
            .try_get("", "cross_tenant_role_permissions_total")?,
        reserved_role_slug_collisions_total: row
            .try_get("", "reserved_role_slug_collisions_total")?,
        system_roles_with_permission_drift_total: drift.system_roles_with_drift.len() as i64,
        missing_system_role_permissions_total: 0,
        extra_system_role_permissions_total: drift.invalid_system_links,
        invalid_static_role_permission_links_total: drift.invalid_links,
    })
}

#[derive(Default)]
struct PermissionDrift {
    system_roles_with_drift: HashSet<Uuid>,
    invalid_system_links: i64,
    invalid_links: i64,
}

async fn load_permission_drift(
    db: &DatabaseTransaction,
) -> Result<PermissionDrift, sea_orm::DbErr> {
    // Structural orphan and cross-tenant links have separate counters above.
    // Scan validly joined links for *all* roles, since a malformed key on a
    // custom role fails authorization just as a malformed system grant does.
    let rows = db
        .query_all_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT r.id AS role_id, r.slug AS role_slug, r.is_system AS is_system, p.resource AS resource, p.action AS action \
             FROM roles r \
             JOIN role_permissions rp ON rp.role_id = r.id \
             JOIN permissions p ON p.id = rp.permission_id AND p.tenant_id = r.tenant_id"
                .to_string(),
        ))
        .await?;

    let mut drift = PermissionDrift::default();
    for row in rows {
        match decode_permission(&row) {
            Ok(_) => {}
            Err(sea_orm::DbErr::Type(_)) => {
                drift.invalid_links += 1;
                let is_system: bool = row.try_get("", "is_system")?;
                let slug: String = row.try_get("", "role_slug")?;
                if is_system
                    && matches!(
                        slug.as_str(),
                        "super_admin" | "admin" | "manager" | "customer"
                    )
                {
                    drift.invalid_system_links += 1;
                    drift
                        .system_roles_with_drift
                        .insert(row.try_get("", "role_id")?);
                }
            }
            Err(error) => return Err(error),
        }
    }
    // A role whose valid grants differ from bootstrap defaults has not drifted.
    Ok(drift)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn diagnostics_distinguish_invalid_memberships_and_custom_grants() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE users (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL);
             CREATE TABLE roles (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, slug TEXT NOT NULL, is_system BOOLEAN NOT NULL);
             CREATE TABLE user_roles (id TEXT PRIMARY KEY, user_id TEXT NOT NULL, role_id TEXT NOT NULL);
             CREATE TABLE permissions (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, resource TEXT NOT NULL, action TEXT NOT NULL);
             CREATE TABLE role_permissions (id TEXT PRIMARY KEY, role_id TEXT NOT NULL, permission_id TEXT NOT NULL);
             INSERT INTO users VALUES ('u1','a'),('u2','a'),('u3','a'),('u4','a');
             INSERT INTO roles VALUES ('custom','a','custom',FALSE),('foreign','b','custom',FALSE);
             INSERT INTO user_roles VALUES ('m1','u1','foreign'),('m2','u2','missing'),('m3','u3','custom');
             INSERT INTO permissions VALUES ('bad','a','ai','providers:manage'),('good','a','users','read');
             INSERT INTO role_permissions VALUES ('g1','custom','bad'),('g2','custom','good');",
        ).await.unwrap();
        let stats = load_consistency_stats(&db).await.unwrap();
        assert_eq!(stats.users_without_roles_total, 3);
        assert_eq!(stats.cross_tenant_user_roles_total, 1);
        assert_eq!(stats.orphan_user_roles_total, 1);
        assert_eq!(stats.invalid_static_role_permission_links_total, 1);
        assert_eq!(stats.system_roles_with_permission_drift_total, 0);
        assert_eq!(stats.extra_system_role_permissions_total, 0);
    }
}
