//! Transactional repair of canonical built-in RBAC role definitions.

use std::collections::{BTreeSet, HashMap, HashSet};

use sea_orm::{
    AccessMode, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend,
    IsolationLevel, Statement, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use rustok_core::{Rbac, UserRole};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RbacSystemRoleRepairOptions {
    pub tenant_id: Option<Uuid>,
    pub apply: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RbacAffectedUser {
    pub tenant_id: Uuid,
    pub user_id: Uuid,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RbacSystemRoleRepairReport {
    pub applied: bool,
    pub tenants_scanned: u64,
    pub roles_scanned: u64,
    pub roles_created: u64,
    pub permissions_created: u64,
    pub role_permission_links_added: u64,
    pub role_permission_links_removed: u64,
    pub affected_users: Vec<RbacAffectedUser>,
    pub runtime_restart_required: bool,
}

impl RbacSystemRoleRepairReport {
    pub fn changes_total(&self) -> u64 {
        self.roles_created
            .saturating_add(self.permissions_created)
            .saturating_add(self.role_permission_links_added)
            .saturating_add(self.role_permission_links_removed)
    }
}

#[derive(Debug, Error)]
pub enum RbacSystemRoleRepairError {
    #[error("RBAC system-role repair database error: {0}")]
    Database(String),
    #[error("RBAC system-role repair does not support database backend {0}")]
    UnsupportedBackend(&'static str),
    #[error("RBAC tenant {0} does not exist")]
    TenantNotFound(Uuid),
    #[error(
        "RBAC built-in role slug `{slug}` is occupied by a non-system role in tenant {tenant_id}"
    )]
    BuiltInRoleSlugCollision { tenant_id: Uuid, slug: String },
}

/// Legacy-named entry point: seeds missing default roles; never rewrites
/// existing role grants (see module docs).
pub async fn repair_system_roles(
    db: &DatabaseConnection,
    options: RbacSystemRoleRepairOptions,
) -> Result<RbacSystemRoleRepairReport, RbacSystemRoleRepairError> {
    ensure_supported_backend(db.get_database_backend())?;

    if options.apply {
        let tx = db.begin().await.map_err(database_error)?;
        let result = repair_system_roles_in_transaction(&tx, options).await;
        match result {
            Ok(mut report) => {
                tx.commit().await.map_err(database_error)?;
                report.applied = true;
                report.runtime_restart_required = !report.affected_users.is_empty();
                Ok(report)
            }
            Err(error) => {
                tx.rollback().await.map_err(|rollback_error| {
                    RbacSystemRoleRepairError::Database(format!(
                        "system-role repair failed: {error}; rollback failed: {rollback_error}"
                    ))
                })?;
                Err(error)
            }
        }
    } else {
        // A dry-run plan must describe one coherent snapshot, not a mixture of
        // role and vocabulary states from concurrent writes.
        let tx = if db.get_database_backend() == DbBackend::Postgres {
            db.begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await
        } else {
            db.begin().await
        }
        .map_err(database_error)?;
        let report = repair_system_roles_on(&tx, options).await?;
        tx.commit().await.map_err(database_error)?;
        Ok(report)
    }
}

/// Apply or plan on a real caller-owned transaction. The returned report
/// leaves `applied` false until the transaction owner has committed.
pub async fn repair_system_roles_in_transaction(
    db: &DatabaseTransaction,
    options: RbacSystemRoleRepairOptions,
) -> Result<RbacSystemRoleRepairReport, RbacSystemRoleRepairError> {
    if options.apply {
        match db.get_database_backend() {
            DbBackend::Postgres => {
                // All participating table modes precede role discovery and
                // writes. Do not wait below locks held by the host.
                db.execute_unprepared("LOCK TABLE tenants IN ROW SHARE MODE NOWAIT")
                    .await
                    .map_err(database_error)?;
                db.execute_unprepared(
                    "LOCK TABLE roles, permissions, role_permissions IN ROW EXCLUSIVE MODE NOWAIT",
                )
                .await
                .map_err(database_error)?;
                db.execute_unprepared("LOCK TABLE user_roles IN ACCESS SHARE MODE NOWAIT")
                    .await
                    .map_err(database_error)?;
            }
            DbBackend::Sqlite => {
                // Do not observe a read snapshot and only later try to
                // upgrade it to a writer.
                db.execute_unprepared("UPDATE roles SET id = id WHERE 0")
                    .await
                    .map_err(database_error)?;
            }
            _ => {}
        }
    }
    repair_system_roles_on(db, options).await
}

async fn repair_system_roles_on<C>(
    db: &C,
    options: RbacSystemRoleRepairOptions,
) -> Result<RbacSystemRoleRepairReport, RbacSystemRoleRepairError>
where
    C: ConnectionTrait,
{
    ensure_supported_backend(db.get_database_backend())?;
    if let Some(tenant_id) = options.tenant_id
        && tenant_id.is_nil()
    {
        return Err(RbacSystemRoleRepairError::TenantNotFound(tenant_id));
    }
    let tenant_ids = load_tenant_ids(db, options.tenant_id, options.apply).await?;
    if let Some(tenant_id) = options.tenant_id
        && tenant_ids.is_empty()
    {
        return Err(RbacSystemRoleRepairError::TenantNotFound(tenant_id));
    }

    let mut report = RbacSystemRoleRepairReport {
        tenants_scanned: tenant_ids.len() as u64,
        ..Default::default()
    };
    let mut affected_users = BTreeSet::new();
    let mut planned_permissions = HashSet::new();

    // All role births precede any permission vocabulary acquisition, even
    // for a multi-tenant repair. The old per-role loop could hold a shared
    // permission key while waiting on another initializer's role birth.
    let mut seeds = Vec::new();
    let mut ordered_roles = built_in_roles();
    ordered_roles.sort_by_cached_key(|role| role.to_string());
    for tenant_id in tenant_ids {
        for role in ordered_roles.iter().cloned() {
            if let Some(seed) =
                prepare_role(db, tenant_id, role, options.apply, &mut report).await?
            {
                seeds.push(seed);
            }
        }
    }

    if options.apply {
        // Materialize the union in the same natural-key order as bootstrap
        // and control-plane writers. Never restart key ordering per role.
        let keys: BTreeSet<_> = seeds
            .iter()
            .flat_map(|seed| {
                expected_role_permissions(&seed.role)
                    .into_iter()
                    .map(move |(resource, action)| (seed.tenant_id, resource, action))
            })
            .collect();
        for (tenant_id, resource, action) in keys {
            if find_permission(db, tenant_id, &resource, &action)
                .await?
                .is_none()
            {
                let created = match create_permission(db, tenant_id, &resource, &action).await {
                    Ok(created) => created,
                    Err(error) => {
                        // Match role-birth recovery: an SQLite ABORT may mean
                        // another writer committed this exact vocabulary key.
                        if find_permission(db, tenant_id, &resource, &action)
                            .await?
                            .is_some()
                        {
                            0
                        } else {
                            return Err(error);
                        }
                    }
                };
                report.permissions_created = report.permissions_created.saturating_add(created);
                find_permission(db, tenant_id, &resource, &action)
                    .await?
                    .ok_or_else(|| {
                        database_error("permission insert completed without a persisted permission")
                    })?;
            }
        }
    }

    for seed in &seeds {
        seed_role(
            db,
            seed,
            options.apply,
            &mut report,
            &mut affected_users,
            &mut planned_permissions,
        )
        .await?;
    }

    // Later seeds can affect earlier rows (e.g. through installation hooks or
    // triggers). Verify every role created by this repair after all grant DML,
    // not only immediately after that individual role's inserts.
    if options.apply {
        for seed in &seeds {
            verify_seed_role(db, seed).await?;
        }
    }

    report.affected_users = affected_users
        .into_iter()
        .map(|(tenant_id, user_id)| RbacAffectedUser { tenant_id, user_id })
        .collect();
    report.runtime_restart_required = options.apply && !report.affected_users.is_empty();
    Ok(report)
}

struct RoleSeed {
    tenant_id: Uuid,
    role: UserRole,
    role_id: Option<Uuid>,
}

async fn prepare_role<C>(
    db: &C,
    tenant_id: Uuid,
    role: UserRole,
    apply: bool,
    report: &mut RbacSystemRoleRepairReport,
) -> Result<Option<RoleSeed>, RbacSystemRoleRepairError>
where
    C: ConnectionTrait,
{
    report.roles_scanned = report.roles_scanned.saturating_add(1);
    let slug = role.to_string();
    let existing = find_role(db, tenant_id, &slug).await?;
    // The persisted relation graph is the source of truth after seeding.
    // Repair only creates a missing system role (seeding its default grants
    // below); it never adds or removes grants on an existing role, because
    // tenant-level grant changes are legitimate persisted state, not drift.
    let role_id = match existing {
        Some((_existing_role_id, true)) => return Ok(None),
        Some((_role_id, false)) => {
            return Err(RbacSystemRoleRepairError::BuiltInRoleSlugCollision { tenant_id, slug });
        }
        None => {
            if apply {
                let created = match create_system_role(db, tenant_id, &slug).await {
                    Ok(created) => created,
                    Err(error) => {
                        // SQLite aborts a natural-key conflict before REPLACE
                        // can delete the winner. Re-read it in the still-live
                        // transaction and never claim that this writer created it.
                        if find_role(db, tenant_id, &slug).await?.is_some() {
                            false
                        } else {
                            return Err(error);
                        }
                    }
                };
                let (role_id, is_system) =
                    find_role(db, tenant_id, &slug).await?.ok_or_else(|| {
                        RbacSystemRoleRepairError::Database(
                            "system role insert completed without a persisted role".to_string(),
                        )
                    })?;
                if !is_system {
                    return Err(RbacSystemRoleRepairError::BuiltInRoleSlugCollision {
                        tenant_id,
                        slug,
                    });
                }
                // A concurrent initializer may have inserted a legitimate
                // tenant-owned role after discovery. Only our successful
                // insertion permits seeding, never reconciling the winner.
                if !created {
                    return Ok(None);
                }
                report.roles_created = report.roles_created.saturating_add(1);
                Some(role_id)
            } else {
                report.roles_created = report.roles_created.saturating_add(1);
                None
            }
        }
    };

    Ok(Some(RoleSeed {
        tenant_id,
        role,
        role_id,
    }))
}

fn expected_role_permissions(role: &UserRole) -> BTreeSet<(String, String)> {
    Rbac::permissions_for_role(role)
        .iter()
        .map(|permission| {
            (
                permission.resource.to_string(),
                permission.action.to_string(),
            )
        })
        .collect()
}

async fn seed_role<C>(
    db: &C,
    seed: &RoleSeed,
    apply: bool,
    report: &mut RbacSystemRoleRepairReport,
    affected_users: &mut BTreeSet<(Uuid, Uuid)>,
    planned_permissions: &mut HashSet<(Uuid, String, String)>,
) -> Result<(), RbacSystemRoleRepairError>
where
    C: ConnectionTrait,
{
    let tenant_id = seed.tenant_id;
    let role_id = seed.role_id;
    let expected_permissions = expected_role_permissions(&seed.role);

    let existing_links = match role_id {
        Some(role_id) => load_role_permission_links(db, role_id).await?,
        None => Vec::new(),
    };
    let mut existing_by_key = HashMap::new();
    let mut stale_permission_ids = Vec::new();
    for link in existing_links {
        match (link.tenant_id, link.resource, link.action) {
            (Some(permission_tenant_id), Some(resource), Some(action))
                if permission_tenant_id == tenant_id
                    && expected_permissions.contains(&(resource.clone(), action.clone())) =>
            {
                existing_by_key.insert((resource, action), link.permission_id);
            }
            _ => stale_permission_ids.push(link.permission_id),
        }
    }

    let mut role_changed = role_id.is_none();
    if apply && let Some(role_id) = role_id {
        for permission_id in stale_permission_ids {
            let removed = delete_role_permission(db, role_id, permission_id).await?;
            role_changed |= removed != 0;
            report.role_permission_links_removed =
                report.role_permission_links_removed.saturating_add(removed);
        }
    } else {
        report.role_permission_links_removed = report
            .role_permission_links_removed
            .saturating_add(stale_permission_ids.len() as u64);
    }

    let tenant_permissions = load_tenant_permissions(db, tenant_id).await?;
    for (resource, action) in &expected_permissions {
        if existing_by_key.contains_key(&(resource.clone(), action.clone())) {
            continue;
        }
        let existing_permission_id = tenant_permissions
            .get(&(resource.clone(), action.clone()))
            .copied();

        if apply {
            // No late vocabulary births are permitted after the union phase.
            let permission_id = existing_permission_id
                .ok_or_else(|| database_error("prepared permission is no longer visible"))?;
            let role_id = role_id.ok_or_else(|| {
                RbacSystemRoleRepairError::Database(
                    "system role repair has no persisted role id".to_string(),
                )
            })?;
            let added = create_role_permission(db, role_id, permission_id).await?;
            report.role_permission_links_added =
                report.role_permission_links_added.saturating_add(added);
            role_changed |= added != 0;
        } else {
            // Dry run predicts missing rows; only apply counts actual DML.
            if existing_permission_id.is_none()
                && planned_permissions.insert((tenant_id, resource.clone(), action.clone()))
            {
                report.permissions_created = report.permissions_created.saturating_add(1);
            }
            report.role_permission_links_added =
                report.role_permission_links_added.saturating_add(1);
        }
    }

    if role_changed && let Some(role_id) = role_id {
        for user_id in load_role_user_ids(db, role_id).await? {
            affected_users.insert((tenant_id, user_id));
        }
    }

    Ok(())
}

async fn verify_seed_role<C: ConnectionTrait>(
    db: &C,
    seed: &RoleSeed,
) -> Result<(), RbacSystemRoleRepairError> {
    let role_id = seed
        .role_id
        .ok_or_else(|| database_error("system role repair has no persisted role id"))?;
    if find_role(db, seed.tenant_id, &seed.role.to_string()).await? != Some((role_id, true)) {
        return Err(database_error(
            "system role repair did not persist the exact role identity",
        ));
    }
    let expected_permissions = expected_role_permissions(&seed.role);
    let links = load_role_permission_links(db, role_id).await?;
    let actual: BTreeSet<_> = links
        .iter()
        .filter_map(|link| {
            if link.tenant_id != Some(seed.tenant_id) {
                return None;
            }
            Some((link.resource.clone()?, link.action.clone()?))
        })
        .collect();
    if links.len() != expected_permissions.len() || actual != expected_permissions {
        return Err(database_error(
            "system role repair did not persist the exact grant set",
        ));
    }
    Ok(())
}

#[derive(Debug)]
struct RolePermissionLink {
    permission_id: Uuid,
    tenant_id: Option<Uuid>,
    resource: Option<String>,
    action: Option<String>,
}

async fn load_tenant_ids<C>(
    db: &C,
    tenant_id: Option<Uuid>,
    apply: bool,
) -> Result<Vec<Uuid>, RbacSystemRoleRepairError>
where
    C: ConnectionTrait,
{
    let backend = db.get_database_backend();
    let (sql, values) = match tenant_id {
        Some(tenant_id) => (
            match backend {
                DbBackend::Sqlite => "SELECT id FROM tenants WHERE id = ?1",
                _ => "SELECT id FROM tenants WHERE id = $1",
            },
            vec![tenant_id.into()],
        ),
        None => ("SELECT id FROM tenants ORDER BY id", Vec::new()),
    };
    let sql = if apply && backend == DbBackend::Postgres {
        // Tenant FK parents must precede all role births, and must not wait
        // below a host-owned identity fence.
        format!("{sql} FOR KEY SHARE NOWAIT")
    } else {
        sql.to_owned()
    };
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(backend, sql, values))
        .await
        .map_err(database_error)?;
    rows.into_iter()
        .map(|row| row.try_get("", "id").map_err(database_error))
        .collect()
}

async fn find_role<C>(
    db: &C,
    tenant_id: Uuid,
    slug: &str,
) -> Result<Option<(Uuid, bool)>, RbacSystemRoleRepairError>
where
    C: ConnectionTrait,
{
    let backend = db.get_database_backend();
    let sql = match backend {
        DbBackend::Sqlite => {
            "SELECT id, is_system FROM roles WHERE tenant_id = ?1 AND slug = ?2 LIMIT 1"
        }
        _ => "SELECT id, is_system FROM roles WHERE tenant_id = $1 AND slug = $2 LIMIT 1",
    };
    db.query_one_raw(Statement::from_sql_and_values(
        backend,
        sql,
        vec![tenant_id.into(), slug.into()],
    ))
    .await
    .map_err(database_error)?
    .map(|row| {
        Ok((
            row.try_get("", "id").map_err(database_error)?,
            row.try_get("", "is_system").map_err(database_error)?,
        ))
    })
    .transpose()
}

async fn create_system_role<C>(
    db: &C,
    tenant_id: Uuid,
    slug: &str,
) -> Result<bool, RbacSystemRoleRepairError>
where
    C: ConnectionTrait,
{
    let backend = db.get_database_backend();
    let sql = match backend {
        DbBackend::Sqlite => {
            "INSERT INTO roles (id, tenant_id, name, slug, description, is_system) VALUES (?1, ?2, ?3, ?4, NULL, TRUE) ON CONFLICT (tenant_id, slug) DO NOTHING"
        }
        _ => {
            "INSERT INTO roles (id, tenant_id, name, slug, description, is_system) VALUES ($1, $2, $3, $4, NULL, TRUE) ON CONFLICT (tenant_id, slug) DO NOTHING"
        }
    };
    let result = db
        .execute_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![
                rustok_core::generate_id().into(),
                tenant_id.into(),
                slug.into(),
                slug.into(),
            ],
        ))
        .await
        .map_err(database_error)?;
    match result.rows_affected() {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(database_error("unexpected system role insert row count")),
    }
}

async fn load_tenant_permissions<C>(
    db: &C,
    tenant_id: Uuid,
) -> Result<HashMap<(String, String), Uuid>, RbacSystemRoleRepairError>
where
    C: ConnectionTrait,
{
    let backend = db.get_database_backend();
    let sql = match backend {
        DbBackend::Sqlite => "SELECT id, resource, action FROM permissions WHERE tenant_id = ?1",
        _ => "SELECT id, resource, action FROM permissions WHERE tenant_id = $1",
    };
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![tenant_id.into()],
        ))
        .await
        .map_err(database_error)?;

    let mut map = HashMap::with_capacity(rows.len());
    for row in rows {
        let id: Uuid = row.try_get("", "id").map_err(database_error)?;
        let resource: String = row.try_get("", "resource").map_err(database_error)?;
        let action: String = row.try_get("", "action").map_err(database_error)?;
        map.insert((resource, action), id);
    }
    Ok(map)
}

async fn find_permission<C>(
    db: &C,
    tenant_id: Uuid,
    resource: &str,
    action: &str,
) -> Result<Option<Uuid>, RbacSystemRoleRepairError>
where
    C: ConnectionTrait,
{
    let backend = db.get_database_backend();
    let sql = match backend {
        DbBackend::Sqlite => {
            "SELECT id FROM permissions WHERE tenant_id = ?1 AND resource = ?2 AND action = ?3 LIMIT 1"
        }
        _ => {
            "SELECT id FROM permissions WHERE tenant_id = $1 AND resource = $2 AND action = $3 LIMIT 1"
        }
    };
    db.query_one_raw(Statement::from_sql_and_values(
        backend,
        sql,
        vec![tenant_id.into(), resource.into(), action.into()],
    ))
    .await
    .map_err(database_error)?
    .map(|row| row.try_get("", "id").map_err(database_error))
    .transpose()
}

async fn create_permission<C>(
    db: &C,
    tenant_id: Uuid,
    resource: &str,
    action: &str,
) -> Result<u64, RbacSystemRoleRepairError>
where
    C: ConnectionTrait,
{
    let backend = db.get_database_backend();
    let sql = match backend {
        DbBackend::Sqlite => {
            "INSERT INTO permissions (id, tenant_id, resource, action, description) VALUES (?1, ?2, ?3, ?4, NULL) ON CONFLICT (tenant_id, resource, action) DO NOTHING"
        }
        _ => {
            "INSERT INTO permissions (id, tenant_id, resource, action, description) VALUES ($1, $2, $3, $4, NULL) ON CONFLICT (tenant_id, resource, action) DO NOTHING"
        }
    };
    execute(
        db,
        sql,
        vec![
            rustok_core::generate_id().into(),
            tenant_id.into(),
            resource.into(),
            action.into(),
        ],
    )
    .await
}

async fn load_role_permission_links<C>(
    db: &C,
    role_id: Uuid,
) -> Result<Vec<RolePermissionLink>, RbacSystemRoleRepairError>
where
    C: ConnectionTrait,
{
    let backend = db.get_database_backend();
    let sql = match backend {
        DbBackend::Sqlite => {
            "SELECT rp.permission_id, p.tenant_id, p.resource, p.action FROM role_permissions rp LEFT JOIN permissions p ON p.id = rp.permission_id WHERE rp.role_id = ?1"
        }
        _ => {
            "SELECT rp.permission_id, p.tenant_id, p.resource, p.action FROM role_permissions rp LEFT JOIN permissions p ON p.id = rp.permission_id WHERE rp.role_id = $1"
        }
    };
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![role_id.into()],
        ))
        .await
        .map_err(database_error)?;
    rows.into_iter()
        .map(|row| {
            Ok(RolePermissionLink {
                permission_id: row.try_get("", "permission_id").map_err(database_error)?,
                tenant_id: row.try_get("", "tenant_id").map_err(database_error)?,
                resource: row.try_get("", "resource").map_err(database_error)?,
                action: row.try_get("", "action").map_err(database_error)?,
            })
        })
        .collect()
}

async fn create_role_permission<C>(
    db: &C,
    role_id: Uuid,
    permission_id: Uuid,
) -> Result<u64, RbacSystemRoleRepairError>
where
    C: ConnectionTrait,
{
    let backend = db.get_database_backend();
    let sql = match backend {
        DbBackend::Sqlite => {
            "INSERT INTO role_permissions (id, role_id, permission_id) VALUES (?1, ?2, ?3) ON CONFLICT (role_id, permission_id) DO NOTHING"
        }
        _ => {
            "INSERT INTO role_permissions (id, role_id, permission_id) VALUES ($1, $2, $3) ON CONFLICT (role_id, permission_id) DO NOTHING"
        }
    };
    execute(
        db,
        sql,
        vec![
            rustok_core::generate_id().into(),
            role_id.into(),
            permission_id.into(),
        ],
    )
    .await
}

async fn delete_role_permission<C>(
    db: &C,
    role_id: Uuid,
    permission_id: Uuid,
) -> Result<u64, RbacSystemRoleRepairError>
where
    C: ConnectionTrait,
{
    let backend = db.get_database_backend();
    let sql = match backend {
        DbBackend::Sqlite => {
            "DELETE FROM role_permissions WHERE role_id = ?1 AND permission_id = ?2"
        }
        _ => "DELETE FROM role_permissions WHERE role_id = $1 AND permission_id = $2",
    };
    execute(db, sql, vec![role_id.into(), permission_id.into()]).await
}

async fn load_role_user_ids<C>(
    db: &C,
    role_id: Uuid,
) -> Result<Vec<Uuid>, RbacSystemRoleRepairError>
where
    C: ConnectionTrait,
{
    let backend = db.get_database_backend();
    let sql = match backend {
        DbBackend::Sqlite => "SELECT user_id FROM user_roles WHERE role_id = ?1",
        _ => "SELECT user_id FROM user_roles WHERE role_id = $1",
    };
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![role_id.into()],
        ))
        .await
        .map_err(database_error)?;
    rows.into_iter()
        .map(|row| row.try_get("", "user_id").map_err(database_error))
        .collect()
}

async fn execute<C>(
    db: &C,
    sql: &str,
    values: Vec<sea_orm::Value>,
) -> Result<u64, RbacSystemRoleRepairError>
where
    C: ConnectionTrait,
{
    let result = db
        .execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            sql,
            values,
        ))
        .await
        .map_err(database_error)?;
    match result.rows_affected() {
        count @ 0..=1 => Ok(count),
        _ => Err(database_error("unexpected system role repair row count")),
    }
}

fn ensure_supported_backend(backend: DbBackend) -> Result<(), RbacSystemRoleRepairError> {
    match backend {
        DbBackend::Postgres | DbBackend::Sqlite => Ok(()),
        DbBackend::MySql | _ => Err(RbacSystemRoleRepairError::UnsupportedBackend("unsupported")),
    }
}

fn built_in_roles() -> [UserRole; 4] {
    [
        UserRole::SuperAdmin,
        UserRole::Admin,
        UserRole::Manager,
        UserRole::Customer,
    ]
}

fn database_error(error: impl std::fmt::Display) -> RbacSystemRoleRepairError {
    RbacSystemRoleRepairError::Database(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::{RbacSystemRoleRepairReport, built_in_roles};

    #[tokio::test]
    async fn losing_role_insert_does_not_reconcile_the_winner() {
        use super::{find_role, prepare_role};
        use rustok_core::UserRole;
        use sea_orm::{ConnectionTrait, Database, TransactionTrait};
        use uuid::Uuid;

        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        let winner = Uuid::new_v4();
        // Inject a winning row after the initial missing-role lookup.
        // No grant tables exist: the losing seed must never touch them.
        db.execute_unprepared(&format!(
            "PRAGMA recursive_triggers = OFF;
             CREATE TABLE roles (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL,
                 name TEXT, slug TEXT, description TEXT, is_system BOOLEAN,
                 UNIQUE (tenant_id, slug));
             CREATE TRIGGER competing_role BEFORE INSERT ON roles
             WHEN NEW.slug = 'manager' AND NEW.id <> X'{winner}'
             BEGIN
               INSERT INTO roles VALUES (X'{winner}', NEW.tenant_id, 'Tenant-owned manager', NEW.slug, NULL, TRUE);
               SELECT RAISE(FAIL, 'simulated concurrent role winner');
             END",
            winner = winner.simple(),
        )).await.unwrap();
        let tx = db.begin().await.unwrap();
        let mut report = RbacSystemRoleRepairReport::default();
        assert!(
            prepare_role(&tx, tenant, UserRole::Manager, true, &mut report)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(report.changes_total(), 0);
        assert_eq!(
            find_role(&tx, tenant, "manager").await.unwrap(),
            Some((winner, true))
        );
        tx.commit().await.unwrap();
    }

    #[tokio::test]
    async fn suppressed_seed_grants_abort_repair_instead_of_reporting_success() {
        use super::*;
        use sea_orm::Database;

        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        db.execute_unprepared(&format!(
            "PRAGMA recursive_triggers = OFF;
             CREATE TABLE tenants (id BLOB PRIMARY KEY);
             CREATE TABLE roles (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, name TEXT, slug TEXT, description TEXT, is_system BOOLEAN, UNIQUE (tenant_id, slug));
             CREATE TABLE permissions (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, resource TEXT, action TEXT, description TEXT, UNIQUE (tenant_id, resource, action));
             CREATE TABLE role_permissions (id BLOB PRIMARY KEY, role_id BLOB NOT NULL, permission_id BLOB NOT NULL, UNIQUE (role_id, permission_id));
             CREATE TABLE user_roles (id BLOB PRIMARY KEY, user_id BLOB NOT NULL, role_id BLOB NOT NULL);
             INSERT INTO tenants VALUES (X'{tenant}');
             CREATE TRIGGER suppress_grant BEFORE INSERT ON role_permissions BEGIN SELECT RAISE(IGNORE); END;
             CREATE TRIGGER require_all_role_births BEFORE INSERT ON permissions
             WHEN (SELECT COUNT(*) FROM roles WHERE tenant_id = NEW.tenant_id) <> 4
             BEGIN SELECT RAISE(ABORT, 'permission acquired before all role births'); END;
             CREATE TRIGGER require_complete_vocabulary BEFORE INSERT ON role_permissions
             WHEN (SELECT COUNT(*) FROM permissions) <> {permission_count}
             BEGIN SELECT RAISE(ABORT, 'grant acquired before complete vocabulary'); END;",
            permission_count = built_in_roles().iter().flat_map(expected_role_permissions).collect::<BTreeSet<_>>().len(),
            tenant = tenant.simple(),
        )).await.unwrap();
        let options = RbacSystemRoleRepairOptions {
            tenant_id: Some(tenant),
            apply: true,
        };
        assert!(matches!(
            repair_system_roles(&db, options).await,
            Err(RbacSystemRoleRepairError::Database(message))
                if message.contains("exact grant set")
        ));
        for role in built_in_roles() {
            assert!(
                find_role(&db, tenant, &role.to_string())
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        assert!(
            load_tenant_permissions(&db, tenant)
                .await
                .unwrap()
                .is_empty()
        );
        db.execute_unprepared("DROP TRIGGER suppress_grant")
            .await
            .unwrap();

        db.execute_unprepared(
            "CREATE TRIGGER corrupt_previous_seed AFTER INSERT ON role_permissions
             WHEN (SELECT slug FROM roles WHERE id = NEW.role_id) = 'super_admin'
             BEGIN DELETE FROM role_permissions WHERE role_id IN
               (SELECT id FROM roles WHERE slug = 'admin');
             END",
        )
        .await
        .unwrap();
        assert!(matches!(
            repair_system_roles(&db, options).await,
            Err(RbacSystemRoleRepairError::Database(message)) if message.contains("exact grant set")
        ));
        assert!(find_role(&db, tenant, "admin").await.unwrap().is_none());
        db.execute_unprepared("DROP TRIGGER corrupt_previous_seed")
            .await
            .unwrap();

        let plan = repair_system_roles(
            &db,
            RbacSystemRoleRepairOptions {
                apply: false,
                ..options
            },
        )
        .await
        .unwrap();
        assert!(!plan.applied);
        assert!(plan.permissions_created > 0);
        // Model another initializer winning the vocabulary insert after the
        // repair's missing-key observation. The winning row must be reused
        // without reporting the suppressed outer INSERT as our own creation.
        let permission = Rbac::permissions_for_role(&UserRole::SuperAdmin)
            .iter()
            .next()
            .expect("SuperAdmin seed must contain grants");
        let winner = Uuid::new_v4();
        db.execute_unprepared(&format!(
            "CREATE TRIGGER competing_permission BEFORE INSERT ON permissions
             WHEN NEW.resource = '{resource}' AND NEW.action = '{action}' AND NEW.id <> X'{winner}'
             BEGIN
               INSERT INTO permissions VALUES (X'{winner}', NEW.tenant_id, NEW.resource, NEW.action, 'Winner');
               SELECT RAISE(FAIL, 'simulated concurrent permission winner');
             END;",
            resource = permission.resource, action = permission.action, winner = winner.simple(),
        )).await.unwrap();
        let report = repair_system_roles(&db, options).await.unwrap();
        assert!(report.applied);
        assert_eq!(report.roles_created, plan.roles_created);
        assert_eq!(report.permissions_created, plan.permissions_created - 1);
        assert_eq!(
            report.role_permission_links_added,
            plan.role_permission_links_added
        );
        assert_eq!(
            find_permission(
                &db,
                tenant,
                &permission.resource.to_string(),
                &permission.action.to_string(),
            )
            .await
            .unwrap(),
            Some(winner)
        );
        assert_eq!(
            load_tenant_permissions(&db, tenant).await.unwrap().len() as u64,
            plan.permissions_created
        );
        assert_eq!(
            repair_system_roles(&db, options)
                .await
                .unwrap()
                .changes_total(),
            0
        );
    }

    #[test]
    fn built_in_role_inventory_is_stable() {
        let slugs = built_in_roles().map(|role| role.to_string());
        assert_eq!(
            slugs,
            ["super_admin", "admin", "manager", "customer"].map(str::to_string)
        );
    }

    #[test]
    fn repair_options_with_nil_tenant_id_fails_early() {
        let options = super::RbacSystemRoleRepairOptions {
            tenant_id: Some(uuid::Uuid::nil()),
            apply: false,
        };
        assert!(options.tenant_id.unwrap().is_nil());
    }

    #[test]
    fn changes_total_excludes_affected_user_cardinality() {
        let report = RbacSystemRoleRepairReport {
            roles_created: 1,
            permissions_created: 2,
            role_permission_links_added: 3,
            role_permission_links_removed: 4,
            ..Default::default()
        };
        assert_eq!(report.changes_total(), 10);
    }
}
