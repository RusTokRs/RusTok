use async_graphql::{Context, FieldError, InputObject, MaybeUndefined, Object, Result};
use rustok_api::{
    AuthContext, AuthPrincipalContext, Permission, StoredLocale, TenantContext,
    graphql::GraphQLError, has_effective_permission,
};
use rustok_core::UserRole;
use sea_orm::{ConnectionTrait, DatabaseConnection, TransactionTrait};
use uuid::Uuid;

use crate::control_plane::{
    ROLE_DEFINITION_PERMISSIONS, ROLE_PRESENTATION_COLUMNS, ROLE_PRESENTATION_JOINS,
    RbacWriteCapabilities, RoleCopyObservation, project_role_display_name, role_metadata_snapshot,
};
use crate::presentation::{RoleCopyPatch, RoleCopyWriteError, SeaOrmRbacPresentationStore};
use crate::services::relation_permission_resolver::decode_permission;

use super::control_plane::{
    prepare_statement, requested_role_locale, require_direct_control_plane_user,
};
use super::types::{
    AssignUserRolePayload, CreateRoleInput, DeleteRolePayload, RoleInfo, RoleMutationPayload,
    UpdateRoleInput,
};
use super::{
    RbacGraphqlRoleWriteError, RbacGraphqlRoleWriterHandle, RbacLockedMutationAuthority,
    RbacMutationAuthorityHandle,
};

#[derive(InputObject)]
pub struct AssignUserRoleInput {
    pub user_id: Uuid,
    /// Exact UUID and slug selected from the tenant's role catalog.
    pub role_id: Uuid,
    pub role_slug: String,
}

#[derive(Default)]
pub struct RbacMutation;

pub(super) fn map_role_write_error(error: RbacGraphqlRoleWriteError) -> FieldError {
    match error {
        RbacGraphqlRoleWriteError::Forbidden(message) => {
            <FieldError as GraphQLError>::permission_denied(&message)
        }
        RbacGraphqlRoleWriteError::NotFound(message) => {
            <FieldError as GraphQLError>::not_found(&message)
        }
        RbacGraphqlRoleWriteError::Conflict(message) => {
            <FieldError as GraphQLError>::bad_user_input(&message)
        }
        RbacGraphqlRoleWriteError::Internal(diagnostic) => {
            tracing::error!(
                %diagnostic,
                code = "rbac.owner_operation_failed",
                "RBAC host operation failed"
            );
            <FieldError as GraphQLError>::internal_error(
                "RBAC operation is temporarily unavailable",
            )
        }
    }
}

async fn prepare_role_authority(ctx: &Context<'_>) -> Result<RbacMutationAuthorityHandle> {
    let handle = ctx
        .data_opt::<RbacMutationAuthorityHandle>()
        .cloned()
        .ok_or_else(|| {
            <FieldError as GraphQLError>::internal_error("RBAC mutation authority is unavailable")
        })?;
    handle.0.prepare().await.map_err(map_role_write_error)?;
    Ok(handle)
}

async fn lock_role_authority(
    handle: &RbacMutationAuthorityHandle,
    tx: &sea_orm::DatabaseTransaction,
    auth: &AuthContext,
    tenant_id: Uuid,
    target_role_id: Option<Uuid>,
) -> Result<RbacLockedMutationAuthority> {
    let mut authority = handle
        .0
        .lock(
            tx,
            tenant_id,
            auth.user_id,
            target_role_id,
            ROLE_DEFINITION_PERMISSIONS,
        )
        .await
        .map_err(map_role_write_error)?;
    // Enforce the owner contract even if an adapter returns raw live grants.
    authority.restrict_to(&auth.permissions);
    if !ROLE_DEFINITION_PERMISSIONS
        .iter()
        .any(|p| has_effective_permission(&authority.permissions, p))
    {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "current role management permission required",
        ));
    }
    Ok(authority)
}

/// Map a storage failure to a generic internal error. Raw database errors
/// (SQL text, constraint names) are logged server-side and never returned to
/// GraphQL clients.
fn internal_db_error<E: std::fmt::Display>(operation: &str, error: E) -> FieldError {
    tracing::error!(%error, operation, "RBAC role mutation storage operation failed");
    <FieldError as GraphQLError>::internal_error("RBAC role storage is temporarily unavailable")
}

fn is_unique_violation(error: &sea_orm::DbErr) -> bool {
    matches!(
        error.sql_err(),
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
    )
}

// Private owner-only error boundary: do not erase the original SQLSTATE
// until the complete transaction has been rolled back and retry decided.
enum RoleAttemptError {
    Statement(sea_orm::DbErr),
    Rejected(FieldError),
}

impl From<FieldError> for RoleAttemptError {
    fn from(error: FieldError) -> Self {
        Self::Rejected(error)
    }
}

impl From<sea_orm::DbErr> for RoleAttemptError {
    fn from(error: sea_orm::DbErr) -> Self {
        Self::Statement(error)
    }
}

impl From<crate::RbacInvalidationGenerationError> for RoleAttemptError {
    fn from(error: crate::RbacInvalidationGenerationError) -> Self {
        match error {
            crate::RbacInvalidationGenerationError::Database(error) => Self::Statement(error),
            other => Self::Rejected(internal_db_error(
                "rbac role invalidation generation",
                other,
            )),
        }
    }
}

/// Match the caller's confirmed identity before starting the write. The
/// transaction still locks and rechecks the same tenant, slug and UUID.
async fn require_role_identity(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    slug: &str,
    role_id: Uuid,
) -> Result<()> {
    if role_id.is_nil() {
        return Err(<FieldError as GraphQLError>::bad_user_input(
            "A non-nil role ID is required",
        ));
    }
    let row = db
        .query_one_raw(prepare_statement(
            db.get_database_backend(),
            "SELECT id FROM roles WHERE tenant_id = ? AND slug = ? LIMIT 1",
            vec![tenant_id.into(), slug.into()],
        ))
        .await
        .map_err(|error| internal_db_error("rbac role identity lookup", error))?
        .ok_or_else(|| {
            <FieldError as GraphQLError>::not_found(&format!("Role '{slug}' not found"))
        })?;
    let persisted_id: Uuid = row
        .try_get("", "id")
        .map_err(|error| internal_db_error("rbac role identity lookup", error))?;
    if persisted_id != role_id {
        return Err(<FieldError as GraphQLError>::conflict(
            "The role identity changed. Reload the role list before continuing.",
        ));
    }
    Ok(())
}

/// Returns Ok only when a fresh attempt is permitted. Commit and host port
/// errors must never be passed to this SQL-statement-only retry boundary.
async fn retry_role_attempt(
    tx: sea_orm::DatabaseTransaction,
    error: RoleAttemptError,
    attempt: u32,
) -> Result<()> {
    match error {
        RoleAttemptError::Statement(error) => {
            if rustok_core::resilience::retry::rollback_for_transaction_retry(tx, &error, attempt)
                .await
                .map_err(|e| internal_db_error("rbac role rollback", e))?
            {
                Ok(())
            } else {
                Err(internal_db_error("rbac role mutation", error))
            }
        }
        RoleAttemptError::Rejected(error) => {
            tx.rollback()
                .await
                .map_err(|e| internal_db_error("rbac role rollback", e))?;
            Err(error)
        }
    }
}

async fn abort_tx(tx: sea_orm::DatabaseTransaction, err: FieldError) -> FieldError {
    if let Err(rollback_error) = tx.rollback().await {
        tracing::warn!(
            error = %rollback_error,
            "RBAC role mutation transaction rollback failed"
        );
    }
    err
}

/// Parse role permissions against the canonical permission vocabulary.
/// Malformed strings are a client error, never silently skipped.
fn parse_role_permissions(raw_permissions: &[String]) -> Result<Vec<Permission>> {
    if raw_permissions.len() > crate::MAX_ROLE_PERMISSION_INPUTS {
        return Err(<FieldError as GraphQLError>::bad_user_input(
            "Too many role permissions",
        ));
    }
    let mut permissions: Vec<Permission> = Vec::with_capacity(raw_permissions.len());
    for raw in raw_permissions {
        if raw.len() > crate::MAX_STATIC_PERMISSION_NAME_BYTES {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Permission name is too long",
            ));
        }
        let permission: Permission = raw.trim().parse().map_err(|_| {
            <FieldError as GraphQLError>::bad_user_input(
                "Invalid permission: expected a canonical '<resource>:<action>' permission",
            )
        })?;
        if !permissions.contains(&permission) {
            permissions.push(permission);
        }
    }
    permissions.sort_by_cached_key(ToString::to_string);
    Ok(permissions)
}

/// Enforce the actor's authority ceiling on role permissions.
/// Existing dormant grants (owned by a currently disabled tenant module and
/// stripped from `actor_permissions` at login) may be retained across saves,
/// whereas active grants and newly added grants require the actor to hold them.
fn authorize_role_permissions(
    actor_permissions: &[Permission],
    availability: Option<&crate::PermissionAvailability>,
    desired: &[Permission],
    already_granted: &[String],
) -> Result<()> {
    for permission in desired {
        if has_effective_permission(actor_permissions, permission) {
            continue;
        }
        let key = permission.to_string();
        let is_retained_dormant = already_granted.contains(&key)
            && matches!(
                availability.map(|snapshot| snapshot.status(&key)),
                Some(crate::ModulePermissionStatus::Disabled(_))
            );
        if !is_retained_dormant {
            return Err(<FieldError as GraphQLError>::permission_denied(&format!(
                "cannot grant permission '{permission}' because it exceeds the current request authority"
            )));
        }
    }
    Ok(())
}

/// Parse role permissions against the canonical permission vocabulary and
/// enforce the actor's authority ceiling with no prior dormant grant retention.
fn parse_and_authorize_role_permissions(
    actor_permissions: &[Permission],
    raw_permissions: &[String],
) -> Result<Vec<Permission>> {
    let permissions = parse_role_permissions(raw_permissions)?;
    authorize_role_permissions(actor_permissions, None, &permissions, &[])?;
    Ok(permissions)
}

/// Reject grants owned by modules disabled for this tenant. Dormant grants
/// already persisted on a role are preserved (they reactivate when the
/// module is enabled again); only *newly added* dormant grants are refused,
/// because granting a permission that cannot take effect is always a
/// configuration mistake.
fn reject_newly_dormant_grants(
    availability: Option<&crate::PermissionAvailability>,
    validated: &[Permission],
    already_granted: &[String],
) -> Result<()> {
    let Some(snapshot) = availability else {
        return Ok(());
    };
    let dormant: Vec<String> = validated
        .iter()
        .filter(|permission| !snapshot.is_active(permission))
        .map(ToString::to_string)
        .filter(|permission| !already_granted.contains(permission))
        .collect();
    if dormant.is_empty() {
        Ok(())
    } else {
        Err(<FieldError as GraphQLError>::bad_user_input(&format!(
            "permissions belong to modules disabled for this tenant and cannot be granted: {}",
            dormant.join(", ")
        )))
    }
}

fn dormant_grant_strings(
    availability: Option<&crate::PermissionAvailability>,
    grants: &[String],
) -> Vec<String> {
    match availability {
        Some(snapshot) => grants
            .iter()
            .filter(|permission| {
                matches!(
                    snapshot.status(permission),
                    crate::ModulePermissionStatus::Disabled(_)
                )
            })
            .cloned()
            .collect(),
        None => Vec::new(),
    }
}

fn permission_parts(permission: &Permission) -> (String, String) {
    (
        permission.resource.to_string(),
        permission.action.to_string(),
    )
}

fn normalize_description(value: &str) -> Result<Option<String>> {
    let trimmed = value.trim();
    if trimmed.chars().count() > 2000 {
        return Err(<FieldError as GraphQLError>::bad_user_input(
            "Role description must be at most 2000 characters",
        ));
    }
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}

// Read back the exact tenant-scoped relation set after DML. A successful
// statement count alone does not establish that a trigger persisted the
// requested grant identity. Do not deduplicate malformed duplicate links.
async fn verify_role_grants_in_tx(
    tx: &sea_orm::DatabaseTransaction,
    backend: sea_orm::DbBackend,
    tenant_id: Uuid,
    role_id: Uuid,
    expected: &[String],
) -> std::result::Result<Vec<String>, RoleAttemptError> {
    let rows = tx
        .query_all_raw(prepare_statement(
            backend,
            "SELECT p.resource, p.action FROM role_permissions rp LEFT JOIN permissions p ON p.id = rp.permission_id AND p.tenant_id = ? WHERE rp.role_id = ?",
            vec![tenant_id.into(), role_id.into()],
        ))
        .await?;
    let mut actual = rows
        .iter()
        .map(|row| decode_permission(row).map(|permission| permission.to_string()))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    actual.sort();
    let mut expected = expected.to_vec();
    expected.sort();
    if actual != expected {
        return Err(internal_db_error(
            "rbac role grant readback",
            "persisted grant set differs from requested grants",
        )
        .into());
    }
    Ok(actual)
}

struct ExpectedRoleDefinition<'a> {
    slug: &'a str,
    name: &'a str,
    description: Option<&'a str>,
    is_system: bool,
}

async fn read_role_definition_in_tx(
    tx: &sea_orm::DatabaseTransaction,
    backend: sea_orm::DbBackend,
    tenant_id: Uuid,
    role_id: Uuid,
    locale: Option<&StoredLocale>,
) -> std::result::Result<sea_orm::QueryResult, RoleAttemptError> {
    let base_columns = "r.slug, r.name, r.description, r.is_system, r.grant_revision";
    let filter = "WHERE r.tenant_id = ? AND r.id = ?";
    let (sql, values) = match locale {
        Some(locale) => (
            format!(
                "SELECT {base_columns}, {ROLE_PRESENTATION_COLUMNS} FROM roles r {ROLE_PRESENTATION_JOINS} {filter}"
            ),
            vec![locale.as_str().into(), tenant_id.into(), role_id.into()],
        ),
        None => (
            format!("SELECT {base_columns} FROM roles r {filter}"),
            vec![tenant_id.into(), role_id.into()],
        ),
    };
    tx.query_one_raw(prepare_statement(backend, &sql, values))
        .await?
        .ok_or_else(|| internal_db_error("rbac role readback", "role is missing").into())
}

struct VerifiedRoleDefinition {
    grant_snapshot: String,
    metadata_snapshot: String,
    display_name: String,
}

fn role_definition_snapshots(
    row: &sea_orm::QueryResult,
    role_id: Uuid,
    localized_locale: Option<&StoredLocale>,
) -> std::result::Result<(String, String), sea_orm::DbErr> {
    let name: String = row.try_get("", "name")?;
    let description: Option<String> = row.try_get("", "description")?;
    let base = role_metadata_snapshot(role_id, &name, description.as_deref());
    let metadata = match localized_locale {
        Some(locale) => RoleCopyObservation::from_row(row)?.bind_metadata_snapshot(&base, locale),
        None => base,
    };
    Ok((
        crate::control_plane::role_grant_snapshot(role_id, row.try_get("", "grant_revision")?)?,
        metadata,
    ))
}

async fn verify_role_definition_in_tx(
    tx: &sea_orm::DatabaseTransaction,
    backend: sea_orm::DbBackend,
    tenant_id: Uuid,
    role_id: Uuid,
    expected: ExpectedRoleDefinition<'_>,
    localized_locale: Option<&StoredLocale>,
) -> std::result::Result<VerifiedRoleDefinition, RoleAttemptError> {
    let localized_locale = localized_locale
        .filter(|_| expected.is_system && expected.slug.parse::<UserRole>().is_ok());
    let row = read_role_definition_in_tx(tx, backend, tenant_id, role_id, localized_locale).await?;
    let slug: String = row.try_get("", "slug")?;
    let name: String = row.try_get("", "name")?;
    let description: Option<String> = row.try_get("", "description")?;
    let is_system: bool = row.try_get("", "is_system")?;
    if slug != expected.slug
        || name != expected.name
        || description.as_deref() != expected.description
        || is_system != expected.is_system
    {
        return Err(internal_db_error(
            "rbac role readback",
            "persisted role definition differs from requested definition",
        )
        .into());
    }
    let (grant_snapshot, metadata_snapshot) =
        role_definition_snapshots(&row, role_id, localized_locale)?;
    let display_name = if localized_locale.is_some() {
        project_role_display_name(&row, &slug, &name, is_system)?
    } else {
        name
    };
    Ok(VerifiedRoleDefinition {
        grant_snapshot,
        metadata_snapshot,
        display_name,
    })
}

async fn grant_role_permissions_in_tx(
    tx: &sea_orm::DatabaseTransaction,
    backend: sea_orm::DbBackend,
    tenant_id: Uuid,
    role_id: Uuid,
    permissions: &[Permission],
) -> std::result::Result<Vec<String>, RoleAttemptError> {
    let mut granted = Vec::with_capacity(permissions.len());
    // All role writers materialize shared vocabulary keys in the same order.
    let mut ordered = permissions.iter().collect::<Vec<_>>();
    ordered.sort_by_cached_key(|permission| permission_parts(permission));
    for permission in ordered {
        let (resource, action) = permission_parts(permission);
        let (resource, action) = (resource.as_str(), action.as_str());

        let find_perm_sql = "SELECT id FROM permissions WHERE tenant_id = ? AND resource = ? AND action = ? LIMIT 1";
        let perm_row = tx
            .query_one_raw(prepare_statement(
                backend,
                find_perm_sql,
                vec![tenant_id.into(), resource.into(), action.into()],
            ))
            .await?;

        let perm_id = match perm_row {
            Some(row) => row.try_get::<Uuid>("", "id")?,
            None => {
                let new_perm_id = rustok_core::generate_id();
                let ins_perm_sql = "INSERT INTO permissions (id, tenant_id, resource, action, description) VALUES (?, ?, ?, ?, NULL) ON CONFLICT (tenant_id, resource, action) DO NOTHING";
                tx.execute_raw(prepare_statement(
                    backend,
                    ins_perm_sql,
                    vec![
                        new_perm_id.into(),
                        tenant_id.into(),
                        resource.into(),
                        action.into(),
                    ],
                ))
                .await?;

                let persisted_row = tx
                    .query_one_raw(prepare_statement(
                        backend,
                        find_perm_sql,
                        vec![tenant_id.into(), resource.into(), action.into()],
                    ))
                    .await?
                    .ok_or_else(|| {
                        <FieldError as GraphQLError>::internal_error(
                            "Permission could not be retrieved after insert",
                        )
                    })?;
                persisted_row.try_get::<Uuid>("", "id")?
            }
        };

        let link_id = rustok_core::generate_id();
        let link_sql = "INSERT INTO role_permissions (id, role_id, permission_id) VALUES (?, ?, ?) ON CONFLICT (role_id, permission_id) DO NOTHING";
        let inserted = tx
            .execute_raw(prepare_statement(
                backend,
                link_sql,
                vec![link_id.into(), role_id.into(), perm_id.into()],
            ))
            .await?;
        // Inputs are deduplicated and this writer owns a new or cleared role.
        // A suppressed insert is not a successful grant or generation effect.
        if inserted.rows_affected() != 1 {
            return Err(
                internal_db_error("rbac role grant insert", "grant link was not inserted").into(),
            );
        }

        granted.push(format!("{resource}:{action}"));
    }
    verify_role_grants_in_tx(tx, backend, tenant_id, role_id, &granted).await
}

#[Object]
impl RbacMutation {
    /// Change one exact native module grant, once per tenant request identifier.
    async fn set_native_role_permission(
        &self,
        ctx: &Context<'_>,
        input: super::native_grants::SetNativeRolePermissionInput,
    ) -> Result<super::native_grants::NativeRolePermissionPayload> {
        super::native_grants::set_native_role_permission(ctx, input).await
    }

    /// Create a new custom role with assigned permissions.
    /// Requires `settings:manage` or `users:manage`.
    async fn create_role(
        &self,
        ctx: &Context<'_>,
        input: CreateRoleInput,
    ) -> Result<RoleMutationPayload> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let principal_context = ctx
            .data::<AuthPrincipalContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;

        require_direct_control_plane_user(auth, *principal_context, tenant.id)?;

        if !RbacWriteCapabilities::from_admitted_permissions(&auth.permissions)
            .manage_role_definitions
        {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "settings:manage or users:manage required to create roles",
            ));
        }

        let name = input.name.trim();
        let slug = input.slug.trim().to_lowercase();
        if name.is_empty() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Role name cannot be empty",
            ));
        }
        if name.chars().count() > 255 {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Role name must be at most 255 characters",
            ));
        }
        let normalized_description = match input.description.as_deref() {
            Some(value) => normalize_description(value)?,
            None => None,
        };
        if slug.len() < 2 || slug.len() > 64 {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Role slug must be between 2 and 64 characters",
            ));
        }
        if !slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Role slug must contain only lowercase letters, numbers, underscores or hyphens",
            ));
        }

        let reserved = ["super_admin", "admin", "manager", "customer"];
        if reserved.contains(&slug.as_str()) {
            return Err(<FieldError as GraphQLError>::bad_user_input(&format!(
                "Role slug '{slug}' is reserved for platform built-in roles"
            )));
        }

        let db = ctx.data::<DatabaseConnection>()?;
        let backend = db.get_database_backend();

        let validated_permissions =
            parse_and_authorize_role_permissions(&auth.permissions, &input.permissions)?;
        let mut attempt = 1;
        loop {
            // Repeat host admission and live credential/grant checks; no
            // authority or transaction-local facts survive rollback.
            let authority_handle = prepare_role_authority(ctx).await?;

            let role_id = rustok_core::generate_id();
            let tx = db
                .begin()
                .await
                .map_err(|e| internal_db_error("rbac role mutation", e))?;

            let authority =
                match lock_role_authority(&authority_handle, &tx, auth, tenant.id, None).await {
                    Ok(authority) => authority,
                    Err(err) => return Err(abort_tx(tx, err).await),
                };
            let availability = &authority.availability;

            // The uniqueness check runs inside the creating transaction; the
            // UNIQUE (tenant_id, slug) index remains the final arbiter under
            // concurrency and its violation is reported as a clean conflict.
            let tx_outcome: std::result::Result<(Vec<String>, VerifiedRoleDefinition), RoleAttemptError> = async {
                authorize_role_permissions(&authority.permissions, availability.as_ref(), &validated_permissions, &[])?;
                reject_newly_dormant_grants(availability.as_ref(), &validated_permissions, &[])?;
                let check_sql = "SELECT id FROM roles WHERE tenant_id = ? AND slug = ? LIMIT 1";
                let existing = tx
                    .query_one_raw(prepare_statement(
                        backend,
                        check_sql,
                        vec![tenant.id.into(), slug.clone().into()],
                    ))
                    .await?;
                if existing.is_some() {
                    return Err(<FieldError as GraphQLError>::bad_user_input(&format!(
                        "A role with slug '{slug}' already exists in this tenant"
                    )).into());
                }

                let insert_role_sql = "INSERT INTO roles (id, tenant_id, name, slug, description, is_system) VALUES (?, ?, ?, ?, ?, FALSE)";
                let inserted = match tx
                    .execute_raw(prepare_statement(
                        backend,
                        insert_role_sql,
                        vec![
                            role_id.into(),
                            tenant.id.into(),
                            name.into(),
                            slug.clone().into(),
                            normalized_description.clone().into(),
                        ],
                    ))
                    .await
                {
                    Ok(result) => result,
                    Err(error) if is_unique_violation(&error) => {
                        return Err(<FieldError as GraphQLError>::bad_user_input(&format!(
                            "A role with slug '{slug}' already exists in this tenant"
                        )).into());
                    }
                    Err(error) => {
                        // SQLite's natural-key guard uses ABORT (not IGNORE)
                        // to preserve multi-row statement atomicity. A row
                        // inserted by a concurrent creator is the same public
                        // conflict as a unique-index violation.
                        let existing = tx
                            .query_one_raw(prepare_statement(
                                backend,
                                check_sql,
                                vec![tenant.id.into(), slug.clone().into()],
                            ))
                            .await?;
                        if existing.is_some() {
                            return Err(<FieldError as GraphQLError>::bad_user_input(&format!(
                                "A role with slug '{slug}' already exists in this tenant"
                            )).into());
                        }
                        return Err(error.into());
                    },
                };
                if inserted.rows_affected() != 1 {
                    // The database's natural-identity guard may deliberately
                    // suppress a concurrent replacement attempt. Re-read the
                    // key in this transaction and report the same conflict as
                    // the preflight/unique-index paths; never claim creation.
                    let existing = tx
                        .query_one_raw(prepare_statement(
                            backend,
                            check_sql,
                            vec![tenant.id.into(), slug.clone().into()],
                        ))
                        .await?;
                    if existing.is_some() {
                        return Err(<FieldError as GraphQLError>::bad_user_input(&format!(
                            "A role with slug '{slug}' already exists in this tenant"
                        )).into());
                    }
                    return Err(internal_db_error("rbac role insert", "role was not inserted").into());
                }

                let grants =
                    grant_role_permissions_in_tx(&tx, backend, tenant.id, role_id, &validated_permissions)
                        .await?;
                let verified = verify_role_definition_in_tx(
                    &tx, backend, tenant.id, role_id,
                    ExpectedRoleDefinition {
                        slug: &slug,
                        name,
                        description: normalized_description.as_deref(),
                        is_system: false,
                    },
                    None,
                ).await?;
                Ok((grants, verified))
            }
            .await;

            let (mut granted_permissions, verified) = match tx_outcome {
                Ok(values) => values,
                Err(err) => {
                    retry_role_attempt(tx, err, attempt).await?;
                    attempt += 1;
                    continue;
                }
            };

            if let Err(error) = authority_handle.0.ensure_deadline(&tx, &authority).await {
                return Err(abort_tx(tx, map_role_write_error(error)).await);
            }
            tx.commit()
                .await
                .map_err(|e| internal_db_error("rbac role mutation", e))?;
            tracing::info!(actor_id = %auth.user_id, tenant_id = %tenant.id, role_slug = %slug, "rbac role created");

            granted_permissions.sort();
            granted_permissions.dedup();

            return Ok(RoleMutationPayload {
                success: true,
                role: Some(RoleInfo {
                    id: Some(role_id.to_string()),
                    grant_snapshot: verified.grant_snapshot,
                    metadata_snapshot: verified.metadata_snapshot,
                    slug,
                    display_name: verified.display_name,
                    description: normalized_description,
                    is_system: false,
                    inactive_permissions: dormant_grant_strings(
                        availability.as_ref(),
                        &granted_permissions,
                    ),
                    permissions: granted_permissions,
                }),
            });
        }
    }

    /// Update an existing role (name, description, or assigned permissions).
    /// Built-in system roles preserve their slug. Super administrator permissions cannot be modified.
    /// Requires `settings:manage` or `users:manage`.
    async fn update_role(
        &self,
        ctx: &Context<'_>,
        input: UpdateRoleInput,
    ) -> Result<RoleMutationPayload> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let principal_context = ctx
            .data::<AuthPrincipalContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;

        require_direct_control_plane_user(auth, *principal_context, tenant.id)?;

        if !RbacWriteCapabilities::from_admitted_permissions(&auth.permissions)
            .manage_role_definitions
        {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "settings:manage or users:manage required to update roles",
            ));
        }

        let slug = input.slug.trim().to_lowercase();
        if input
            .name
            .as_ref()
            .is_some_and(|value| value.trim().is_empty())
        {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Role name cannot be empty",
            ));
        }
        if input
            .name
            .as_ref()
            .is_some_and(|value| value.trim().chars().count() > 255)
        {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Role name must be at most 255 characters",
            ));
        }
        if let MaybeUndefined::Value(ref value) = input.description
            && value.trim().chars().count() > 2000
        {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Role description must be at most 2000 characters",
            ));
        }
        let db = ctx.data::<DatabaseConnection>()?;
        let backend = db.get_database_backend();
        let requested_locale = requested_role_locale(ctx)
            .map_err(|e| internal_db_error("rbac role presentation locale", e))?;

        let role_id = input.role_id;
        require_role_identity(db, tenant.id, &slug, role_id).await?;

        // Default roles are persisted tenant records and are editable
        // (name, description, permissions) within the actor's authority
        // ceiling enforced below. The single exception is the break-glass
        // super administrator: its grant set is immutable through this
        // endpoint so a tenant can never lock itself out of recovery.
        if slug == "super_admin" && input.permissions.is_some() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Super administrator permissions are immutable and cannot be restricted",
            ));
        }

        let grant_replacement = match (&input.permissions, input.expected_grant_snapshot.as_deref())
        {
            (None, None) => None,
            (Some(_), None) => {
                return Err(<FieldError as GraphQLError>::bad_user_input(
                    "expectedGrantSnapshot is required when replacing role permissions",
                ));
            }
            (None, Some(_)) => {
                return Err(<FieldError as GraphQLError>::bad_user_input(
                    "expectedGrantSnapshot can only accompany a permission replacement",
                ));
            }
            (Some(raw), Some(snapshot)) => {
                let valid = snapshot.len() <= 56
                    && snapshot.split_once(':').is_some_and(|(id, revision)| {
                        let (Ok(id), Ok(revision)) = (id.parse::<Uuid>(), revision.parse::<i64>())
                        else {
                            return false;
                        };
                        crate::control_plane::role_grant_snapshot(id, revision)
                            .is_ok_and(|canonical| canonical == snapshot)
                    });
                if !valid {
                    return Err(<FieldError as GraphQLError>::bad_user_input(
                        "expectedGrantSnapshot is not a valid RBAC grant snapshot",
                    ));
                }
                Some((parse_role_permissions(raw)?, snapshot))
            }
        };

        let edits_metadata = input.name.is_some() || !input.description.is_undefined();
        let metadata_snapshot = match (edits_metadata, input.expected_metadata_snapshot.as_deref())
        {
            (false, None) => None,
            (true, Some(snapshot))
                if snapshot.len() == 64
                    && snapshot
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) =>
            {
                Some(snapshot)
            }
            (true, Some(_)) => {
                return Err(<FieldError as GraphQLError>::bad_user_input(
                    "expectedMetadataSnapshot is not a valid RBAC metadata snapshot",
                ));
            }
            (true, None) => {
                return Err(<FieldError as GraphQLError>::bad_user_input(
                    "expectedMetadataSnapshot is required when editing role metadata",
                ));
            }
            (false, Some(_)) => {
                return Err(<FieldError as GraphQLError>::bad_user_input(
                    "expectedMetadataSnapshot can only accompany a role metadata edit",
                ));
            }
        };

        // Dormant grants already on the role are preserved across saves;
        // adding a *new* grant of a disabled module is refused. The existing
        // grants are read under the role row lock below to avoid a concurrent
        // permission replacement racing this check.
        // Resolve the optional host notifier before the transaction. The durable
        // generation remains mandatory even when no fast-path notifier exists.
        let role_writer = if grant_replacement.is_some() {
            ctx.data_opt::<RbacGraphqlRoleWriterHandle>()
                .map(|handle| handle.0.clone())
        } else {
            None
        };

        let mut attempt = 1;
        loop {
            // Repeat host admission and live credential/grant checks; no
            // authority or transaction-local facts survive rollback.
            let authority_handle = prepare_role_authority(ctx).await?;
            // The grant revoker must see credentials committed by issuance
            // that won the tenant lock before this transaction.
            let tx = if backend == sea_orm::DbBackend::Postgres && grant_replacement.is_some() {
                db.begin_with_config(Some(sea_orm::IsolationLevel::ReadCommitted), None)
                    .await
            } else {
                db.begin().await
            }
            .map_err(|e| internal_db_error("rbac role mutation", e))?;

            if grant_replacement.is_some()
                && let Err(error) = authority_handle
                    .0
                    .lock_role_grant_replacement_fence_on(&tx, tenant.id)
                    .await
            {
                return Err(abort_tx(tx, map_role_write_error(error)).await);
            }

            let authority =
                match lock_role_authority(&authority_handle, &tx, auth, tenant.id, Some(role_id))
                    .await
                {
                    Ok(authority) => authority,
                    Err(err) => return Err(abort_tx(tx, err).await),
                };
            let availability = &authority.availability;

            // Lock and read current metadata inside the transaction so concurrent
            // renames/edits or deletes are serialized. Revalidate the requested slug
            // as well as the ID: a concurrent SQL rename can change break-glass status.
            let requested_desc_patch: Option<Option<String>> = match input.description {
                MaybeUndefined::Undefined => None,
                MaybeUndefined::Null => Some(None),
                MaybeUndefined::Value(ref value) => Some(normalize_description(value)?),
            };
            let requested_name = input.name.as_ref().map(|n| n.trim().to_string());
            let tx_outcome: std::result::Result<(
                VerifiedRoleDefinition,
                Option<String>,
                bool,
                Vec<String>,
                Option<u64>,
            ), RoleAttemptError> = async {
                let lock_role_sql = match backend {
                    sea_orm::DbBackend::Sqlite => {
                        "UPDATE roles SET updated_at = updated_at WHERE tenant_id = ? AND id = ? AND slug = ? RETURNING name, description, is_system, grant_revision"
                    }
                    sea_orm::DbBackend::Postgres | sea_orm::DbBackend::MySql | _ => {
                        "SELECT name, description, is_system, grant_revision FROM roles WHERE tenant_id = ? AND id = ? AND slug = ? LIMIT 1 FOR UPDATE"
                    }
                };
                let tx_role = tx
                    .query_one_raw(prepare_statement(
                        backend,
                        lock_role_sql,
                        vec![tenant.id.into(), role_id.into(), slug.clone().into()],
                    ))
                    .await?
                    .ok_or_else(|| {
                        <FieldError as GraphQLError>::not_found(&format!("Role '{slug}' not found"))
                    })?;

                let current_name: String = tx_role
                    .try_get("", "name")?;
                let current_desc: Option<String> = tx_role
                    .try_get("", "description")?;
                let is_system: bool = tx_role
                    .try_get("", "is_system")?;

                let mut previous_grant_count = 0;
                let mut unchanged_grants = None;
                if let Some((new_permissions, expected)) = grant_replacement.as_ref() {
                    let actual = crate::control_plane::role_grant_snapshot(
                        role_id,
                        tx_role.try_get("", "grant_revision")?,
                    )?;
                    if actual != *expected {
                        return Err(<FieldError as GraphQLError>::conflict(
                            "Role permissions changed. Reload the page and reconcile your draft before saving again.",
                        ).into());
                    }

                    let current_rows = tx
                        .query_all_raw(prepare_statement(
                            backend,
                            "SELECT p.resource, p.action FROM role_permissions rp LEFT JOIN permissions p ON p.id = rp.permission_id AND p.tenant_id = ? WHERE rp.role_id = ?",
                            vec![tenant.id.into(), role_id.into()],
                        ))
                        .await?;
                    previous_grant_count = current_rows.len() as u64;
                    let mut current_grants = Vec::with_capacity(current_rows.len());
                    for row in current_rows {
                        current_grants.push(decode_permission(&row)?.to_string());
                    }
                    authorize_role_permissions(
                        &auth.permissions,
                        availability.as_ref(),
                        new_permissions,
                        &current_grants,
                    )?;
                    authorize_role_permissions(
                        &authority.permissions, availability.as_ref(), new_permissions, &current_grants,
                    )?;
                    reject_newly_dormant_grants(
                        availability.as_ref(),
                        new_permissions,
                        &current_grants,
                    )?;
                    // Compare the entire locked relation set, not just effective
                    // permission coverage. Do not deduplicate persisted rows:
                    // malformed duplicates must never qualify as an exact no-op.
                    current_grants.sort();
                    let desired: Vec<_> = new_permissions.iter().map(ToString::to_string).collect();
                    if current_grants == desired {
                        unchanged_grants = Some(current_grants);
                    }
                }
                let builtin = if is_system {
                    slug.parse::<UserRole>().ok()
                } else {
                    None
                };
                let copy_observation = match metadata_snapshot {
                    Some(expected) => {
                        let base =
                            role_metadata_snapshot(role_id, &current_name, current_desc.as_deref());
                        let observation = if builtin.is_some() {
                            let row = read_role_definition_in_tx(
                                &tx, backend, tenant.id, role_id, Some(&requested_locale),
                            ).await?;
                            Some(RoleCopyObservation::from_row(&row)?)
                        } else {
                            None
                        };
                        let observed = match &observation {
                            Some(copy) => copy.bind_metadata_snapshot(&base, &requested_locale),
                            None => base,
                        };
                        if observed != expected {
                            return Err(<FieldError as GraphQLError>::conflict(
                                "Role metadata changed. Reload the page and reconcile your draft before saving again.",
                            ).into());
                        }
                        observation
                    }
                    None => None,
                };
                let permissions_updated = grant_replacement.is_some() && unchanged_grants.is_none();

                let name_updated = requested_name.is_some();
                let desc_updated = requested_desc_patch.is_some();
                let new_name = requested_name.unwrap_or(current_name);
                let new_desc = match requested_desc_patch {
                    Some(patch) => patch,
                    None => current_desc,
                };

                let update_role_sql = "UPDATE roles SET name = ?, description = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?";
                let update_result = tx
                    .execute_raw(prepare_statement(
                        backend,
                        update_role_sql,
                        vec![
                            new_name.clone().into(),
                            new_desc.clone().into(),
                            role_id.into(),
                        ],
                    ))
                    .await?;
                if update_result.rows_affected() != 1 {
                    return Err(<FieldError as GraphQLError>::not_found(&format!(
                        "Role '{slug}' not found"
                    )).into());
                }

                if let (Some(builtin), Some(observation)) = (&builtin, &copy_observation) {
                    SeaOrmRbacPresentationStore::sync_builtin_role_copy_on(
                        &tx,
                        tenant.id,
                        &slug,
                        builtin,
                        &requested_locale,
                        RoleCopyPatch {
                            name: name_updated.then_some(new_name.as_str()),
                            description: desc_updated.then_some(new_desc.as_deref()),
                            fallback_name: &new_name,
                            fallback_description: new_desc.as_deref(),
                        },
                        observation,
                    ).await.map_err(|error| match error {
                        RoleCopyWriteError::Conflict => <FieldError as GraphQLError>::conflict(
                            "Role translation changed. Reload the page and reconcile your draft before saving again.",
                        ).into(),
                        RoleCopyWriteError::Database(error) => RoleAttemptError::Statement(error),
                    })?;
                }

                let final_permissions = if let Some(grants) = unchanged_grants {
                    verify_role_grants_in_tx(&tx, backend, tenant.id, role_id, &grants).await?
                } else if let Some((new_permissions, _)) = grant_replacement.as_ref()
                {
                    let del_links_sql = "DELETE FROM role_permissions WHERE role_id = ?";
                    let deleted = tx.execute_raw(prepare_statement(
                        backend,
                        del_links_sql,
                        vec![role_id.into()],
                    ))
                    .await?;
                    if deleted.rows_affected() != previous_grant_count {
                        return Err(internal_db_error("rbac role grant delete", "grant link deletion was incomplete").into());
                    }

                    grant_role_permissions_in_tx(&tx, backend, tenant.id, role_id, new_permissions)
                        .await?
                } else {
                    let cur_perms_sql = "SELECT p.resource, p.action FROM role_permissions rp JOIN permissions p ON p.id = rp.permission_id WHERE rp.role_id = ? AND p.tenant_id = ?";
                    let rows = tx
                        .query_all_raw(prepare_statement(
                            backend,
                            cur_perms_sql,
                            vec![role_id.into(), tenant.id.into()],
                        ))
                        .await?;
                    let mut existing_permissions = Vec::with_capacity(rows.len());
                    for row in rows {
                        existing_permissions.push(decode_permission(&row)?.to_string());
                    }
                    existing_permissions
                };

                let verified = verify_role_definition_in_tx(
                    &tx, backend, tenant.id, role_id,
                    ExpectedRoleDefinition {
                        slug: &slug,
                        name: &new_name,
                        description: new_desc.as_deref(),
                        is_system,
                    },
                    Some(&requested_locale),
                ).await?;

                // The relation triggers own actual grant changes. Finish their
                // deferred PostgreSQL effects at the SQL-only tail, before
                // the credential deadline check and commit. Do not publish
                // an intermediate generation or reserve a redundant marker.
                let committed_generation = if permissions_updated {
                    authority_handle.0.revoke_role_delegation_on(&tx, tenant.id, role_id).await?;
                    Some(crate::flush_static_relation_invalidation_generation(&tx).await?)
                } else {
                    None
                };

                Ok((verified, new_desc, is_system, final_permissions, committed_generation))
            }
            .await;

            let (verified, new_desc, is_system, mut final_permissions, committed_generation) =
                match tx_outcome {
                    Ok(values) => values,
                    Err(err) => {
                        retry_role_attempt(tx, err, attempt).await?;
                        attempt += 1;
                        continue;
                    }
                };

            if let Err(error) = authority_handle.0.ensure_deadline(&tx, &authority).await {
                return Err(abort_tx(tx, map_role_write_error(error)).await);
            }
            if tx.commit().await.is_err() {
                if committed_generation.is_some()
                    && let Some(writer) = role_writer.as_ref()
                    && let Err(error) = writer
                        .role_permissions_commit_unconfirmed(&tenant.id, &role_id)
                        .await
                {
                    tracing::error!(
                        %error, tenant_id = %tenant.id, role_id = %role_id,
                        "RBAC unconfirmed commit local invalidation failed"
                    );
                }
                tracing::error!(
                    tenant_id = %tenant.id, role_id = %role_id,
                    error_code = "rbac_commit_unconfirmed",
                    "RBAC role mutation commit was not confirmed"
                );
                return Err(<FieldError as GraphQLError>::internal_error(
                    "RBAC role mutation commit was not confirmed",
                ));
            }

            // The grant change is already committed, so a fast-path failure must
            // not make the client believe it rolled back. Durable-generation
            // watchers can recover if both notification attempts fail or are skipped.
            if let (Some(generation), Some(writer)) = (committed_generation, role_writer.as_ref())
                && writer
                    .role_permissions_committed(&tenant.id, &role_id, generation)
                    .await
                    .is_err()
                && let Err(error) = writer
                    .role_permissions_committed(&tenant.id, &role_id, generation)
                    .await
            {
                tracing::error!(
                    %error,
                    tenant_id = %tenant.id,
                    role_id = %role_id,
                    generation,
                    "RBAC role permission change committed but fast invalidation failed; durable generation reconciliation must recover"
                );
            }

            tracing::info!(actor_id = %auth.user_id, tenant_id = %tenant.id, role_slug = %slug, permissions_updated = committed_generation.is_some(), "rbac role updated");
            final_permissions.sort();
            final_permissions.dedup();

            return Ok(RoleMutationPayload {
                success: true,
                role: Some(RoleInfo {
                    id: Some(role_id.to_string()),
                    grant_snapshot: verified.grant_snapshot,
                    metadata_snapshot: verified.metadata_snapshot,
                    slug,
                    display_name: verified.display_name,
                    description: new_desc,
                    is_system,
                    inactive_permissions: dormant_grant_strings(
                        availability.as_ref(),
                        &final_permissions,
                    ),
                    permissions: final_permissions,
                }),
            });
        }
    }

    /// Delete a role.
    /// Only the super administrator role can never be deleted; every other
    /// role — including the seeded defaults `admin`/`manager`/`customer` —
    /// can be deleted while it is unassigned and has no artifact grants or operation history.
    /// Requires `settings:manage` or `users:manage` and the confirmed identity and snapshots.
    async fn delete_role(
        &self,
        ctx: &Context<'_>,
        slug: String,
        role_id: Uuid,
        expected_grant_snapshot: String,
        expected_metadata_snapshot: String,
    ) -> Result<DeleteRolePayload> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let principal_context = ctx
            .data::<AuthPrincipalContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;

        require_direct_control_plane_user(auth, *principal_context, tenant.id)?;

        if !RbacWriteCapabilities::from_admitted_permissions(&auth.permissions)
            .manage_role_definitions
        {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "settings:manage or users:manage required to delete roles",
            ));
        }

        let slug = slug.trim().to_lowercase();
        let db = ctx.data::<DatabaseConnection>()?;
        let backend = db.get_database_backend();
        require_role_identity(db, tenant.id, &slug, role_id).await?;

        // Core platform invariant: the super administrator role must NEVER be
        // deleted (break-glass recovery account). All other roles, including
        // the seeded defaults, are ordinary tenant records and may be deleted
        // while unassigned. The slug is sufficient here: `create_role`
        // reserves this slug, so no custom role can carry it.
        if slug == "super_admin" {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Cannot delete the super administrator role",
            ));
        }

        let requested_locale = requested_role_locale(ctx)
            .map_err(|error| internal_db_error("resolve role presentation locale", error))?;
        let mut attempt = 1;
        loop {
            // Repeat host admission and live credential/grant checks; no
            // authority or transaction-local facts survive rollback.
            let authority_handle = prepare_role_authority(ctx).await?;
            let tx = match backend {
                sea_orm::DbBackend::Postgres => {
                    db.begin_with_config(Some(sea_orm::IsolationLevel::ReadCommitted), None)
                        .await
                }
                _ => db.begin().await,
            }
            .map_err(|e| internal_db_error("rbac role mutation", e))?;
            let authority =
                match lock_role_authority(&authority_handle, &tx, auth, tenant.id, Some(role_id))
                    .await
                {
                    Ok(authority) => authority,
                    Err(err) => return Err(abort_tx(tx, err).await),
                };

            // Re-verify the role inside the deleting transaction: the lookup
            // above ran outside it, so a concurrent delete or slug change must
            // surface as not-found. The old slug is not proof of break-glass status.
            let tx_outcome: std::result::Result<(), RoleAttemptError> = async {
                let lock_role_sql = match backend {
                    sea_orm::DbBackend::Sqlite => {
                        "UPDATE roles SET updated_at = updated_at WHERE tenant_id = ? AND id = ? AND slug = ? RETURNING is_system"
                    }
                    sea_orm::DbBackend::Postgres | sea_orm::DbBackend::MySql | _ => {
                        "SELECT is_system FROM roles WHERE tenant_id = ? AND id = ? AND slug = ? LIMIT 1 FOR UPDATE"
                    }
                };
                let tx_role = tx
                    .query_one_raw(prepare_statement(
                        backend,
                        lock_role_sql,
                        vec![tenant.id.into(), role_id.into(), slug.clone().into()],
                    ))
                    .await?;
                let tx_role = tx_role.ok_or_else(|| {
                    <FieldError as GraphQLError>::not_found(&format!("Role '{slug}' not found"))
                })?;

                // The confirmed state is checked after the role lock and before any cleanup.
                // Keep it fixed across transaction retries; never confirm a newer version.
                let is_system: bool = tx_role.try_get("", "is_system")?;
                let localized_locale =
                    (is_system && slug.parse::<UserRole>().is_ok()).then_some(&requested_locale);
                let definition = read_role_definition_in_tx(
                    &tx, backend, tenant.id, role_id, localized_locale,
                ).await?;
                let (grant_snapshot, metadata_snapshot) =
                    role_definition_snapshots(&definition, role_id, localized_locale)?;
                if grant_snapshot != expected_grant_snapshot
                    || metadata_snapshot != expected_metadata_snapshot
                {
                    return Err(<FieldError as GraphQLError>::conflict(
                        "Role changed. Reload the role list and confirm deletion again.",
                    ).into());
                }

                // Integrity invariant, checked inside the deleting transaction so a
                // concurrent assignment cannot race past it (no TOCTOU window), and a
                // failed count read fails closed instead of reading as zero.
                let count_sql = "SELECT COUNT(*) as cnt FROM user_roles WHERE role_id = ?";
                let count_row = tx
                    .query_one_raw(prepare_statement(backend, count_sql, vec![role_id.into()]))
                    .await?
                    .ok_or_else(|| {
                        <FieldError as GraphQLError>::internal_error(
                            "Role assignment count query returned no row",
                        )
                    })?;
                let count: i64 = count_row
                    .try_get("", "cnt")?;
                if count > 0 {
                    return Err(<FieldError as GraphQLError>::bad_user_input(&format!(
                        "Cannot delete role '{slug}' because it is currently assigned to {count} user(s). Reassign them first."
                    )).into());
                }

                // Artifact grants require a separate explicit revocation; operation
                // receipts are durable history, not role-owned cascade data.
                // The role fence excludes concurrent artifact assignment writers.
                if backend == sea_orm::DbBackend::Postgres {
                    tx.execute_unprepared(
                        "LOCK TABLE rbac_artifact_role_permissions, rbac_artifact_role_permission_operations, rbac_native_role_permissions IN ACCESS SHARE MODE NOWAIT",
                    ).await?;
                    let visibility = tx.query_one_raw(prepare_statement(
                        backend,
                        "SELECT NOT row_security_active('rbac_artifact_role_permissions'::regclass) AND NOT row_security_active('rbac_artifact_role_permission_operations'::regclass) AND NOT row_security_active('rbac_native_role_permissions'::regclass) AS complete",
                        vec![],
                    )).await?.ok_or_else(|| {
                        <FieldError as GraphQLError>::internal_error("Artifact role dependency visibility unavailable")
                    })?;
                    if !visibility.try_get::<bool>("", "complete")? {
                        return Err(<FieldError as GraphQLError>::internal_error(
                            "Artifact role dependency visibility incomplete",
                        ).into());
                    }
                }
                let dependencies = tx.query_one_raw(prepare_statement(
                    backend,
                    "SELECT EXISTS(SELECT 1 FROM rbac_artifact_role_permissions WHERE tenant_id = ? AND role_id = ?) AS has_grants, EXISTS(SELECT 1 FROM rbac_artifact_role_permission_operations WHERE tenant_id = ? AND role_id = ?) AS has_history, EXISTS(SELECT 1 FROM rbac_native_role_permissions WHERE tenant_id = ? AND role_id = ?) AS has_native_grants",
                    vec![tenant.id.into(), role_id.into(), tenant.id.into(), role_id.into(), tenant.id.into(), role_id.into()],
                )).await?.ok_or_else(|| {
                    <FieldError as GraphQLError>::internal_error("Artifact role dependency lookup returned no row")
                })?;
                if dependencies.try_get::<bool>("", "has_grants")? {
                    return Err(<FieldError as GraphQLError>::conflict(
                        "Cannot delete a role with active artifact permissions. Revoke them explicitly.",
                    ).into());
                }
                if dependencies.try_get::<bool>("", "has_native_grants")? {
                    return Err(<FieldError as GraphQLError>::conflict(
                        "Cannot delete a role with native module permissions. Revoke them explicitly.",
                    ).into());
                }
                if dependencies.try_get::<bool>("", "has_history")? {
                    return Err(<FieldError as GraphQLError>::conflict(
                        "Cannot delete a role with retained artifact permission operation history.",
                    ).into());
                }

                let del_links_sql = "DELETE FROM role_permissions WHERE role_id = ?";
                tx.execute_raw(prepare_statement(
                    backend,
                    del_links_sql,
                    vec![role_id.into()],
                ))
                .await?;

                let del_role_sql = "DELETE FROM roles WHERE tenant_id = ? AND id = ? AND slug = ?";
                let delete_result = tx
                    .execute_raw(prepare_statement(
                        backend,
                        del_role_sql,
                        vec![tenant.id.into(), role_id.into(), slug.clone().into()],
                    ))
                    .await?;
                if delete_result.rows_affected() != 1 {
                    return Err(<FieldError as GraphQLError>::not_found(&format!(
                        "Role '{slug}' not found"
                    )).into());
                }
                Ok(())
            }
            .await;

            if let Err(err) = tx_outcome {
                retry_role_attempt(tx, err, attempt).await?;
                attempt += 1;
                continue;
            }

            if let Err(error) = authority_handle.0.ensure_deadline(&tx, &authority).await {
                return Err(abort_tx(tx, map_role_write_error(error)).await);
            }
            tx.commit()
                .await
                .map_err(|e| internal_db_error("rbac role mutation", e))?;
            tracing::info!(actor_id = %auth.user_id, tenant_id = %tenant.id, role_slug = %slug, "rbac role deleted");

            return Ok(DeleteRolePayload {
                success: true,
                role_id,
                slug,
            });
        }
    }

    /// Replace a user's role with the selected tenant-persisted role.
    /// Both the UUID and slug are rechecked under the host's write locks.
    async fn assign_user_role(
        &self,
        ctx: &Context<'_>,
        input: AssignUserRoleInput,
    ) -> Result<AssignUserRolePayload> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let principal_context = ctx
            .data::<AuthPrincipalContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;

        require_direct_control_plane_user(auth, *principal_context, tenant.id)?;

        if input.user_id.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "user_id must not be nil",
            ));
        }

        if !RbacWriteCapabilities::from_admitted_permissions(&auth.permissions).assign_user_roles {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "users:manage required to assign roles",
            ));
        }

        if input.role_id.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "roleId must not be nil",
            ));
        }
        let slug = input.role_slug.trim().to_ascii_lowercase();
        if !(2..=64).contains(&slug.len())
            || !slug
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "roleSlug must be 2-64 characters of lowercase letters, numbers, underscores or hyphens",
            ));
        }
        let writer = ctx.data::<RbacGraphqlRoleWriterHandle>()?;

        writer
            .0
            .assign_user_role(
                &tenant.id,
                &auth.user_id,
                &input.user_id,
                input.role_id,
                &slug,
            )
            .await
            .map_err(map_role_write_error)?;

        Ok(AssignUserRolePayload {
            success: true,
            user_id: input.user_id.to_string(),
            role_id: input.role_id,
            role: slug,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_and_authorize_role_permissions, parse_role_permissions};
    use rustok_api::{Permission, graphql::ErrorCode};

    #[test]
    fn role_permission_input_is_bounded_before_parsing() {
        assert!(
            parse_role_permissions(&["x".repeat(crate::MAX_STATIC_PERMISSION_NAME_BYTES + 1)])
                .is_err()
        );
        assert!(
            parse_role_permissions(&vec![
                "users:read".into();
                crate::MAX_ROLE_PERMISSION_INPUTS + 1
            ])
            .is_err()
        );
        assert_eq!(
            parse_role_permissions(&["users:read".into(), "users:read".into()]).unwrap(),
            vec![rustok_api::Permission::USERS_READ]
        );
    }

    #[test]
    fn owner_errors_keep_public_codes_and_redact_internal_diagnostics() {
        use super::RbacGraphqlRoleWriteError as Error;
        let marker = "private host diagnostic";
        let cases = [
            (
                Error::Internal(marker.into()),
                ErrorCode::InternalError,
                "RBAC operation is temporarily unavailable",
            ),
            (
                Error::Forbidden("Current role management permission required".into()),
                ErrorCode::PermissionDenied,
                "Current role management permission required",
            ),
            (
                Error::NotFound("Selected role no longer exists".into()),
                ErrorCode::NotFound,
                "Selected role no longer exists",
            ),
            (
                Error::Conflict("Reload the role before saving again".into()),
                ErrorCode::BadUserInput,
                "Reload the role before saving again",
            ),
        ];
        for (error, code, message) in cases {
            let public = super::map_role_write_error(error);
            assert_eq!(public.message, message);
            assert_eq!(
                public
                    .extensions
                    .as_ref()
                    .and_then(|values| values.get("code")),
                Some(&async_graphql::Value::from(code.as_str()))
            );
        }
    }

    #[test]
    fn role_unique_conflict_does_not_classify_formatted_diagnostics() {
        assert!(!super::is_unique_violation(&sea_orm::DbErr::Custom(
            "duplicate unique constraint 23505".into(),
        )));
    }

    #[tokio::test]
    async fn rejected_role_attempt_rolls_back_without_retry() {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE retry_role_probe (id INTEGER PRIMARY KEY)")
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared("INSERT INTO retry_role_probe VALUES (1)")
            .await
            .unwrap();
        let error = super::RoleAttemptError::Statement(sea_orm::DbErr::Custom("55P03".into()));
        assert!(super::retry_role_attempt(tx, error, 1).await.is_err());
        let row = db
            .query_one_raw(sea_orm::Statement::from_string(
                db.get_database_backend(),
                "SELECT COUNT(*) AS cnt FROM retry_role_probe",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "cnt").unwrap(), 0);
    }

    #[test]
    fn rejects_malformed_and_unknown_permissions() {
        let actor = vec![Permission::USERS_MANAGE];
        assert!(parse_and_authorize_role_permissions(&actor, &["foo:bar".to_string()]).is_err());
        assert!(parse_and_authorize_role_permissions(&actor, &["users".to_string()]).is_err());
    }

    #[test]
    fn rejects_grants_above_actor_authority() {
        let actor = vec![Permission::USERS_READ];
        assert!(
            parse_and_authorize_role_permissions(&actor, &["tenants:manage".to_string()]).is_err()
        );
        assert!(parse_and_authorize_role_permissions(&actor, &["users:read".to_string()]).is_ok());
    }

    #[test]
    fn accepts_multisegment_ai_permissions_within_authority() {
        let actor = vec![Permission::AI_PROVIDERS_MANAGE];
        let parsed =
            parse_and_authorize_role_permissions(&actor, &["ai:providers:manage".to_string()])
                .expect("canonical AI permission");
        assert_eq!(parsed, vec![Permission::AI_PROVIDERS_MANAGE]);
    }
}
