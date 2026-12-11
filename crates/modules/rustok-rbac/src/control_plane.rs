use std::collections::{BTreeMap, BTreeSet, HashMap, hash_map::Entry};

use rustok_api::{
    AuthPrincipalKind, Permission, StoredLocale, has_any_effective_permission,
    has_effective_permission,
};
use rustok_core::UserRole;
use sea_orm::{ConnectionTrait, DbBackend, QueryResult, Statement, Value};
use thiserror::Error;
use uuid::Uuid;

use crate::services::module_availability::PermissionAvailability;
use crate::services::relation_permission_resolver::decode_permission;

/// Host-neutral authenticated facts required by the RBAC control-plane policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RbacControlPlanePrincipal {
    pub tenant_id: Uuid,
    pub principal_kind: AuthPrincipalKind,
}

/// Fail-closed admission errors for tenant-scoped RBAC control-plane operations.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum RbacControlPlaneAdmissionError {
    #[error("RBAC control plane requires a direct, session-bound user principal")]
    DirectSessionRequired,
    #[error("authenticated principal belongs to another tenant")]
    TenantMismatch,
}

/// Require a direct user whose authenticated tenant matches the routed tenant
/// before any RBAC role or permission control-plane admission.
///
/// Authentication validates grant, client and session invariants once and stores
/// the resulting typed principal kind in the shared authorization context.
/// Delegated users and services remain valid for data-plane operations admitted
/// by their effective permissions, but they cannot enter RBAC control-plane state.
pub fn require_direct_control_plane_user(
    principal: RbacControlPlanePrincipal,
    tenant_id: Uuid,
) -> Result<(), RbacControlPlaneAdmissionError> {
    if !principal.principal_kind.is_direct_user() {
        return Err(RbacControlPlaneAdmissionError::DirectSessionRequired);
    }

    if principal.tenant_id.is_nil() || tenant_id.is_nil() || principal.tenant_id != tenant_id {
        return Err(RbacControlPlaneAdmissionError::TenantMismatch);
    }

    Ok(())
}

/// Shared read gate; callers separately admit a direct tenant-matching principal.
pub fn has_control_plane_read_permission(permissions: &[Permission]) -> bool {
    has_any_effective_permission(
        permissions,
        &[Permission::SETTINGS_READ, Permission::USERS_READ],
    )
}

/// View exact historical assignments only with both audit and user-management grants.
pub fn has_role_assignment_history_permission(permissions: &[Permission]) -> bool {
    [Permission::LOGS_LIST, Permission::USERS_MANAGE]
        .iter()
        .all(|required| rustok_api::has_effective_permission(permissions, required))
}

#[cfg(test)]
#[test]
fn role_assignment_history_requires_both_grants() {
    assert!(!has_role_assignment_history_permission(&[
        Permission::LOGS_LIST
    ]));
    assert!(!has_role_assignment_history_permission(&[
        Permission::USERS_MANAGE
    ]));
    assert!(!has_role_assignment_history_permission(&[
        Permission::LOGS_LIST,
        Permission::USERS_READ,
    ]));
    assert!(has_role_assignment_history_permission(&[
        Permission::LOGS_LIST,
        Permission::USERS_MANAGE,
    ]));
}

pub(crate) const ROLE_DEFINITION_PERMISSIONS: &[Permission] =
    &[Permission::SETTINGS_MANAGE, Permission::USERS_MANAGE];

/// Request-time visibility hints; owner mutations still re-admit live authority.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "graphql", derive(async_graphql::SimpleObject))]
pub struct RbacWriteCapabilities {
    pub manage_role_definitions: bool,
    pub assign_user_roles: bool,
}

impl RbacWriteCapabilities {
    /// Call only for an admitted direct principal of the routed tenant.
    pub fn from_admitted_permissions(permissions: &[Permission]) -> Self {
        Self {
            manage_role_definitions: has_any_effective_permission(
                permissions,
                ROLE_DEFINITION_PERMISSIONS,
            ),
            assign_user_roles: has_effective_permission(permissions, &Permission::USERS_MANAGE),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantPermissionCatalogRecord {
    pub id: String,
    pub resource: String,
    pub action: String,
    pub description: Option<String>,
    pub module_slug: Option<String>,
    pub module_status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantRoleOverviewRecord {
    pub id: Option<Uuid>,
    pub grant_snapshot: String,
    pub metadata_snapshot: String,
    pub slug: String,
    pub display_name: String,
    pub description: Option<String>,
    pub is_system: bool,
    pub permissions: Vec<String>,
    pub inactive_permissions: Vec<String>,
}

fn prepare_control_plane_statement(backend: DbBackend, sql: &str, values: Vec<Value>) -> Statement {
    let rewritten = match backend {
        DbBackend::Postgres => {
            let mut out = String::with_capacity(sql.len() + 16);
            let mut index = 1usize;
            for ch in sql.chars() {
                if ch == '?' {
                    out.push('$');
                    out.push_str(&index.to_string());
                    index += 1;
                } else {
                    out.push(ch);
                }
            }
            out
        }
        _ => sql.to_string(),
    };
    Statement::from_sql_and_values(backend, rewritten, values)
}

fn builtin_seed_display_name(role: &UserRole) -> &'static str {
    match role {
        UserRole::SuperAdmin => "Super Admin",
        UserRole::Admin => "Admin",
        UserRole::Manager => "Manager",
        UserRole::Customer => "Customer",
    }
}

pub(crate) const ROLE_PRESENTATION_COLUMNS: &str = "exact_copy.name AS exact_name, source_copy.name AS source_name, \
     exact_copy.copy_revision AS exact_revision, source_copy.copy_revision AS source_revision";
pub(crate) const ROLE_PRESENTATION_JOINS: &str = "LEFT JOIN rbac_localized_presentations exact_copy \
       ON exact_copy.tenant_id = r.tenant_id AND exact_copy.resource_kind = 'role' \
       AND exact_copy.resource_key = r.slug AND exact_copy.locale = ? \
     LEFT JOIN rbac_localized_presentations source_copy \
       ON source_copy.tenant_id = r.tenant_id AND source_copy.resource_kind = 'role' \
       AND source_copy.resource_key = r.slug AND source_copy.locale = 'en'";

pub(crate) struct RoleCopyObservation {
    pub exact_revision: Option<i64>,
    source_revision: Option<i64>,
    #[cfg(feature = "graphql")]
    pub source_name: Option<String>,
}

impl RoleCopyObservation {
    pub(crate) fn from_row(row: &QueryResult) -> Result<Self, sea_orm::DbErr> {
        let exact_revision: Option<i64> = row.try_get("", "exact_revision")?;
        let source_revision: Option<i64> = row.try_get("", "source_revision")?;
        if exact_revision.is_some_and(|revision| revision < 1)
            || source_revision.is_some_and(|revision| revision < 1)
        {
            return Err(sea_orm::DbErr::Custom(
                "invalid RBAC presentation copy revision".into(),
            ));
        }
        Ok(Self {
            exact_revision,
            source_revision,
            #[cfg(feature = "graphql")]
            source_name: row.try_get("", "source_name")?,
        })
    }

    /// The original localized metadata a role editor is confirming. The
    /// English fallback matters only while the requested locale has no copy.
    pub(crate) fn bind_metadata_snapshot(&self, base: &str, locale: &StoredLocale) -> String {
        hex::encode(rustok_api::digest::sha256_digest(&[
            b"rustok/rbac/role-localized-metadata/v1",
            base.as_bytes(),
            &(locale.as_str().len() as u64).to_be_bytes(),
            locale.as_str().as_bytes(),
            &self.exact_revision.unwrap_or_default().to_be_bytes(),
            &if self.exact_revision.is_none() {
                self.source_revision.unwrap_or_default().to_be_bytes()
            } else {
                0_i64.to_be_bytes()
            },
        ]))
    }
}

pub(crate) fn builtin_role_display_name(
    builtin: &UserRole,
    persisted_name: &str,
    exact_name: Option<String>,
    source_name: Option<String>,
) -> String {
    exact_name.unwrap_or_else(|| {
        let seed_name = builtin_seed_display_name(builtin);
        if !persisted_name.trim().is_empty() && persisted_name != seed_name {
            persisted_name.to_owned()
        } else {
            source_name.unwrap_or_else(|| seed_name.to_owned())
        }
    })
}

pub(crate) fn project_role_display_name(
    row: &QueryResult,
    slug: &str,
    persisted_name: &str,
    is_system: bool,
) -> Result<String, sea_orm::DbErr> {
    if is_system && let Ok(builtin) = slug.parse::<UserRole>() {
        return Ok(builtin_role_display_name(
            &builtin,
            persisted_name,
            row.try_get("", "exact_name")?,
            row.try_get("", "source_name")?,
        ));
    }
    Ok(persisted_name.to_owned())
}

pub(crate) fn role_presentation_locale(
    locale: Option<&str>,
) -> Result<StoredLocale, sea_orm::DbErr> {
    match locale.and_then(|tag| StoredLocale::new(tag).ok()) {
        Some(locale) => Ok(locale),
        None => StoredLocale::new("en").map_err(|error| sea_orm::DbErr::Custom(error.to_string())),
    }
}

/// Project the advertised vocabulary and tenant-persisted static permission
/// descriptions using the typed runtime decoder and host availability snapshot.
pub async fn load_tenant_permission_catalog_on<C: ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    availability: Option<&PermissionAvailability>,
) -> Result<Vec<TenantPermissionCatalogRecord>, sea_orm::DbErr> {
    if tenant_id.is_nil() {
        return Err(sea_orm::DbErr::Custom(
            "tenant_id must not be nil when loading RBAC permission catalog".to_string(),
        ));
    }
    let availability_fields = |perm_id: &str| -> (Option<String>, String) {
        match availability {
            Some(snapshot) => {
                let status = snapshot.status(perm_id);
                (
                    status.module_slug().map(ToString::to_string),
                    status.as_str().to_string(),
                )
            }
            None => (None, "core".to_string()),
        }
    };
    let mut permissions_map: BTreeMap<String, TenantPermissionCatalogRecord> = BTreeMap::new();

    // 1. Seed canonical platform catalog
    for permission in Permission::CATALOG {
        let perm_id = permission.to_string();
        let (module_slug, module_status) = availability_fields(&perm_id);
        permissions_map.insert(
            perm_id.clone(),
            TenantPermissionCatalogRecord {
                id: perm_id,
                resource: permission.resource.to_string(),
                action: permission.action.to_string(),
                description: None,
                module_slug,
                module_status,
            },
        );
    }

    // 2. Overlay persisted static vocabulary and descriptions. Artifact grants
    // have a separate owner catalog and must not enter this typed surface.
    let backend = db.get_database_backend();
    let perm_query_sql = "SELECT DISTINCT resource, action, description FROM permissions WHERE tenant_id = ? ORDER BY resource ASC, action ASC";
    let rows = db
        .query_all_raw(prepare_control_plane_statement(
            backend,
            perm_query_sql,
            vec![tenant_id.into()],
        ))
        .await?;
    {
        let mut overlaid = BTreeSet::new();
        for row in rows {
            let permission = decode_permission(&row)?;
            let resource = permission.resource.to_string();
            let action = permission.action.to_string();
            let permission_id = permission.to_string();
            let stored_resource: String = row.try_get("", "resource")?;
            let stored_action: String = row.try_get("", "action")?;
            // Prefer canonical metadata when stored spellings collide.
            let first = overlaid.insert(permission_id.clone());
            if !first && (stored_resource != resource || stored_action != action) {
                continue;
            }
            let description: Option<String> = row.try_get("", "description")?;
            let (module_slug, module_status) = availability_fields(&permission_id);
            permissions_map.insert(
                permission_id.clone(),
                TenantPermissionCatalogRecord {
                    id: permission_id,
                    resource,
                    action,
                    description,
                    module_slug,
                    module_status,
                },
            );
        }
    }

    Ok(permissions_map.into_values().collect())
}

pub(crate) fn role_grant_snapshot(id: Uuid, revision: i64) -> Result<String, sea_orm::DbErr> {
    if id.is_nil() || revision < 0 {
        return Err(sea_orm::DbErr::Custom(
            "invalid RBAC grant snapshot".to_string(),
        ));
    }
    Ok(format!("{id}:{revision}"))
}

/// Base compare-and-set witness for the persisted role definition, independent
/// of grants. Built-in role edits also bind the relevant locale copy revisions.
/// Lengths and presence are explicit
/// so distinct field values cannot share the same digest input.
pub(crate) fn role_metadata_snapshot(id: Uuid, name: &str, description: Option<&str>) -> String {
    let description_value = description.unwrap_or_default();
    hex::encode(rustok_api::digest::sha256_digest(&[
        b"rustok/rbac/role-metadata/v1",
        id.as_bytes(),
        &(name.len() as u64).to_be_bytes(),
        name.as_bytes(),
        &[u8::from(description.is_some())],
        description_value.as_bytes(),
    ]))
}

/// Read persisted tenant roles, permission grants, and localized built-in display
/// names from the authoritative relational store.
pub async fn load_tenant_roles_overview_on<C: ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    availability: Option<&PermissionAvailability>,
    locale: Option<&str>,
) -> Result<Vec<TenantRoleOverviewRecord>, sea_orm::DbErr> {
    if tenant_id.is_nil() {
        return Err(sea_orm::DbErr::Custom(
            "tenant_id must not be nil when loading RBAC role overview".to_string(),
        ));
    }

    let requested_locale = role_presentation_locale(locale)?;
    let backend = db.get_database_backend();
    // One statement observes role identity, grants and display names together.
    // Keep roles with zero grants; exclude foreign-tenant permission links.
    let rows = db
        .query_all_raw(prepare_control_plane_statement(
            backend,
            &format!(
                "SELECT r.id, r.slug, r.name, r.description, r.is_system, r.grant_revision, \
                        p.id AS permission_id, p.resource, p.action, {ROLE_PRESENTATION_COLUMNS} \
                 FROM roles r \
                 LEFT JOIN (role_permissions rp JOIN permissions p ON p.id = rp.permission_id) \
                   ON rp.role_id = r.id AND p.tenant_id = r.tenant_id \
                 {ROLE_PRESENTATION_JOINS} WHERE r.tenant_id = ?"
            ),
            vec![requested_locale.as_str().into(), tenant_id.into()],
        ))
        .await?;

    let mut by_id: HashMap<Uuid, TenantRoleOverviewRecord> = HashMap::new();
    for row in rows {
        let id: Uuid = row.try_get("", "id")?;
        let record = match by_id.entry(id) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let slug: String = row.try_get("", "slug")?;
                let persisted_name: String = row.try_get("", "name")?;
                let is_system: bool = row.try_get("", "is_system")?;
                let description: Option<String> = row.try_get("", "description")?;
                let base_snapshot =
                    role_metadata_snapshot(id, &persisted_name, description.as_deref());
                let metadata_snapshot = if is_system && slug.parse::<UserRole>().is_ok() {
                    RoleCopyObservation::from_row(&row)?
                        .bind_metadata_snapshot(&base_snapshot, &requested_locale)
                } else {
                    base_snapshot
                };
                let display_name =
                    project_role_display_name(&row, &slug, &persisted_name, is_system)?;
                entry.insert(TenantRoleOverviewRecord {
                    id: Some(id),
                    grant_snapshot: role_grant_snapshot(id, row.try_get("", "grant_revision")?)?,
                    metadata_snapshot,
                    slug,
                    display_name,
                    description,
                    is_system,
                    permissions: Vec::new(),
                    inactive_permissions: Vec::new(),
                })
            }
        };
        if row.try_get::<Option<Uuid>>("", "permission_id")?.is_some() {
            record
                .permissions
                .push(decode_permission(&row)?.to_string());
        }
    }

    let mut roles: Vec<_> = by_id.into_values().collect();
    for role in &mut roles {
        role.permissions.sort();
        role.permissions.dedup();
        if let Some(snapshot) = availability {
            role.inactive_permissions = role
                .permissions
                .iter()
                .filter(|permission| !snapshot.status(permission).is_active())
                .cloned()
                .collect();
        }
    }
    roles.sort_by(|left, right| {
        right
            .is_system
            .cmp(&left.is_system)
            .then_with(|| left.slug.cmp(&right.slug))
            .then_with(|| left.id.cmp(&right.id))
    });

    Ok(roles)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn principal(tenant_id: Uuid, principal_kind: AuthPrincipalKind) -> RbacControlPlanePrincipal {
        RbacControlPlanePrincipal {
            tenant_id,
            principal_kind,
        }
    }

    #[test]
    fn read_admission_accepts_either_read_or_its_manage_grant() {
        for permission in [
            Permission::SETTINGS_READ,
            Permission::USERS_READ,
            Permission::SETTINGS_MANAGE,
            Permission::USERS_MANAGE,
        ] {
            assert!(has_control_plane_read_permission(&[permission]));
        }
        assert!(!has_control_plane_read_permission(&[]));
        assert!(!has_control_plane_read_permission(&[
            Permission::POSTS_MANAGE
        ]));
    }

    #[test]
    fn direct_user_is_allowed_for_matching_tenant() {
        let tenant_id = Uuid::new_v4();

        assert_eq!(
            require_direct_control_plane_user(
                principal(tenant_id, AuthPrincipalKind::DirectUser),
                tenant_id,
            ),
            Ok(())
        );
    }

    #[test]
    fn delegated_and_service_principals_are_denied_even_with_management_permission() {
        for principal_kind in [AuthPrincipalKind::DelegatedUser, AuthPrincipalKind::Service] {
            let tenant_id = Uuid::new_v4();

            assert_eq!(
                require_direct_control_plane_user(principal(tenant_id, principal_kind), tenant_id,),
                Err(RbacControlPlaneAdmissionError::DirectSessionRequired)
            );
        }
    }

    #[test]
    fn cross_tenant_context_is_denied() {
        let principal = principal(Uuid::new_v4(), AuthPrincipalKind::DirectUser);

        assert_eq!(
            require_direct_control_plane_user(principal, Uuid::new_v4()),
            Err(RbacControlPlaneAdmissionError::TenantMismatch)
        );
    }

    #[test]
    fn nil_tenant_id_is_denied() {
        let nil_tenant = Uuid::nil();
        let valid_tenant = Uuid::new_v4();

        assert_eq!(
            require_direct_control_plane_user(
                principal(nil_tenant, AuthPrincipalKind::DirectUser),
                nil_tenant,
            ),
            Err(RbacControlPlaneAdmissionError::TenantMismatch)
        );

        assert_eq!(
            require_direct_control_plane_user(
                principal(valid_tenant, AuthPrincipalKind::DirectUser),
                nil_tenant,
            ),
            Err(RbacControlPlaneAdmissionError::TenantMismatch)
        );

        assert_eq!(
            require_direct_control_plane_user(
                principal(nil_tenant, AuthPrincipalKind::DirectUser),
                valid_tenant,
            ),
            Err(RbacControlPlaneAdmissionError::TenantMismatch)
        );
    }
}
