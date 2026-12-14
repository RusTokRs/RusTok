use std::collections::HashMap;

use rustok_core::{UserRole, UserStatus};
use rustok_events::RbacRoleMutationEvent;
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RbacRoleMutationFacts {
    pub tenant_id: Uuid,
    pub actor_id: Uuid,
    pub actor_tenant_id: Uuid,
    pub actor_role: UserRole,
    pub target_user_id: Uuid,
    pub target_tenant_id: Uuid,
    pub target_role: UserRole,
    pub target_status: UserStatus,
    pub requested_role: UserRole,
    pub resulting_status: UserStatus,
    /// True only when the target has exactly one tenant role assignment and it
    /// is the requested canonical built-in role.
    pub assignment_is_exact: bool,
    /// Active super administrators in the same tenant after excluding the
    /// target user. This fact is consumed only when the mutation would remove
    /// the target from the active super-administrator set.
    pub remaining_active_super_admins: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RbacRoleMutationOutcome {
    Noop,
    Apply(RbacRoleMutationPlan),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RbacRoleMutationPlan {
    tenant_id: Uuid,
    actor_id: Uuid,
    target_user_id: Uuid,
    previous_role: UserRole,
    new_role: UserRole,
    change: RbacRoleMutationChange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RbacRoleMutationChange {
    RoleReplaced,
    AssignmentRepaired,
}

impl RbacRoleMutationPlan {
    pub fn tenant_id(&self) -> Uuid {
        self.tenant_id
    }

    pub fn actor_id(&self) -> Uuid {
        self.actor_id
    }

    pub fn target_user_id(&self) -> Uuid {
        self.target_user_id
    }

    pub fn previous_role(&self) -> &UserRole {
        &self.previous_role
    }

    pub fn new_role(&self) -> &UserRole {
        &self.new_role
    }

    pub fn change(&self) -> RbacRoleMutationChange {
        self.change
    }

    pub fn integration_event(
        &self,
        durable_generation: u64,
    ) -> Result<RbacRoleMutationEvent, RbacRoleMutationPolicyError> {
        if durable_generation == 0 {
            return Err(RbacRoleMutationPolicyError::InvalidDurableGeneration);
        }

        Ok(match self.change {
            RbacRoleMutationChange::RoleReplaced => RbacRoleMutationEvent::user_role_replaced(
                self.target_user_id,
                self.previous_role.to_string(),
                self.new_role.to_string(),
                durable_generation,
            ),
            RbacRoleMutationChange::AssignmentRepaired => {
                RbacRoleMutationEvent::user_role_assignment_repaired(
                    self.target_user_id,
                    self.new_role.to_string(),
                    durable_generation,
                )
            }
        })
    }
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum RbacRoleMutationPolicyError {
    #[error("RBAC role mutation identity `{0}` must not be nil")]
    NilIdentity(&'static str),
    #[error("RBAC role mutation actor tenant does not match the requested tenant")]
    ActorTenantMismatch,
    #[error("RBAC role mutation target tenant does not match the requested tenant")]
    TargetTenantMismatch,
    #[error("cannot assign a peer or higher-privileged role")]
    CannotAssignPeerOrHigherRole,
    #[error("cannot modify a peer or higher-privileged user")]
    CannotManagePeerOrHigherUser,
    #[error(
        "cannot assign role `{role}` because permission `{permission}` exceeds the current request authority"
    )]
    RequestAuthorityCeiling {
        role: UserRole,
        permission: rustok_api::Permission,
    },
    #[error("cannot remove, demote, or deactivate the last active super administrator")]
    LastActiveSuperAdmin,
    #[error("built-in role `{0}` must be assigned through the canonical role path")]
    BuiltInRoleRequiresCanonicalPath(String),
    #[error(
        "cannot assign role `{role_slug}` because permission `{permission}` exceeds the current request authority"
    )]
    CustomRequestAuthorityCeiling {
        role_slug: String,
        permission: rustok_api::Permission,
    },
    #[error(
        "assigning a role with module permissions requires direct-session module administration authority"
    )]
    ArtifactRoleDelegationForbidden,
    #[error(
        "managing a user with module permissions requires direct-session module administration authority"
    )]
    ArtifactUserManagementForbidden,
    #[error("RBAC role mutation durable generation must be greater than zero")]
    InvalidDurableGeneration,
}

pub fn plan_user_role_mutation(
    facts: RbacRoleMutationFacts,
) -> Result<RbacRoleMutationOutcome, RbacRoleMutationPolicyError> {
    let holds_super_admin = facts.target_role == UserRole::SuperAdmin;
    plan_user_role_mutation_with_membership(facts, holds_super_admin)
}

// Effective hierarchy and canonical break-glass membership are distinct.
fn plan_user_role_mutation_with_membership(
    facts: RbacRoleMutationFacts,
    holds_super_admin: bool,
) -> Result<RbacRoleMutationOutcome, RbacRoleMutationPolicyError> {
    validate_identity("tenant_id", facts.tenant_id)?;
    validate_identity("actor_id", facts.actor_id)?;
    validate_identity("actor_tenant_id", facts.actor_tenant_id)?;
    validate_identity("target_user_id", facts.target_user_id)?;
    validate_identity("target_tenant_id", facts.target_tenant_id)?;

    if facts.actor_tenant_id != facts.tenant_id {
        return Err(RbacRoleMutationPolicyError::ActorTenantMismatch);
    }
    if facts.target_tenant_id != facts.tenant_id {
        return Err(RbacRoleMutationPolicyError::TargetTenantMismatch);
    }
    require_role_assignment(&facts.actor_role, &facts.requested_role)?;
    require_user_management(
        facts.actor_id,
        facts.target_user_id,
        &facts.actor_role,
        &facts.target_role,
    )?;

    let removes_active_super_admin = holds_super_admin
        && facts.target_status == UserStatus::Active
        && (facts.requested_role != UserRole::SuperAdmin
            || facts.resulting_status != UserStatus::Active);
    if removes_active_super_admin && facts.remaining_active_super_admins == 0 {
        return Err(RbacRoleMutationPolicyError::LastActiveSuperAdmin);
    }

    // Effective rank is for authorization, not membership equality. A
    // built-in role may carry grants that project to a higher rank.
    if facts.assignment_is_exact {
        return Ok(RbacRoleMutationOutcome::Noop);
    }

    let change = if facts.target_role == facts.requested_role {
        RbacRoleMutationChange::AssignmentRepaired
    } else {
        RbacRoleMutationChange::RoleReplaced
    };
    Ok(RbacRoleMutationOutcome::Apply(RbacRoleMutationPlan {
        tenant_id: facts.tenant_id,
        actor_id: facts.actor_id,
        target_user_id: facts.target_user_id,
        previous_role: facts.target_role,
        new_role: facts.requested_role,
        change,
    }))
}

fn validate_identity(field: &'static str, value: Uuid) -> Result<(), RbacRoleMutationPolicyError> {
    if value.is_nil() {
        Err(RbacRoleMutationPolicyError::NilIdentity(field))
    } else {
        Ok(())
    }
}

pub fn require_role_assignment(
    actor_role: &UserRole,
    requested_role: &UserRole,
) -> Result<(), RbacRoleMutationPolicyError> {
    if actor_role.can_assign_role(requested_role) {
        Ok(())
    } else {
        Err(RbacRoleMutationPolicyError::CannotAssignPeerOrHigherRole)
    }
}

pub fn require_user_management(
    actor_id: Uuid,
    target_user_id: Uuid,
    actor_role: &UserRole,
    target_role: &UserRole,
) -> Result<(), RbacRoleMutationPolicyError> {
    validate_identity("actor_id", actor_id)?;
    validate_identity("target_user_id", target_user_id)?;
    if actor_id == target_user_id || actor_role.can_manage_role(target_role) {
        Ok(())
    } else {
        Err(RbacRoleMutationPolicyError::CannotManagePeerOrHigherUser)
    }
}

/// A privileged role must fit inside the token's effective permission ceiling.
/// Customer provisioning is the baseline users:create/users:manage operation.
pub fn require_request_role_grant(
    actor_role: &UserRole,
    authority: &[rustok_api::Permission],
    requested_role: &UserRole,
) -> Result<(), RbacRoleMutationPolicyError> {
    require_role_assignment(actor_role, requested_role)?;
    if requested_role != &UserRole::Customer {
        for permission in rustok_core::Rbac::permissions_for_role(requested_role) {
            if !crate::has_effective_permission_in_set(authority, permission) {
                return Err(RbacRoleMutationPolicyError::RequestAuthorityCeiling {
                    role: requested_role.clone(),
                    permission: *permission,
                });
            }
        }
    }
    Ok(())
}

#[derive(Debug, Error)]
pub enum RbacRolePersistenceError {
    #[error(transparent)]
    Database(#[from] sea_orm::DbErr),
    #[error(transparent)]
    Assignment(#[from] crate::RbacRoleAssignmentError),
    #[error(transparent)]
    Policy(#[from] RbacRoleMutationPolicyError),
    #[error("RBAC target user was not found in the requested tenant")]
    TargetNotFound,
    #[error("RBAC role `{0}` was not found in the requested tenant")]
    RoleNotFound(String),
    #[error("active super administrator role assignment is inconsistent")]
    InconsistentAuthority,
    #[error("RBAC primary role projection accepts at most {MAX_ROLE_PROJECTION_USERS} user IDs")]
    RoleProjectionBatchTooLarge,
}

/// The requested change to a user's participation in the active administrator set.
#[derive(Clone, Debug, Default)]
pub struct RbacUserAuthorityChange {
    pub role: Option<UserRole>,
    pub status: Option<UserStatus>,
    pub deleting: bool,
}

fn role_statement<C: sea_orm::ConnectionTrait>(
    db: &C,
    sql: &str,
    values: Vec<sea_orm::Value>,
) -> Result<sea_orm::Statement, sea_orm::DbErr> {
    let backend = db.get_database_backend();
    if !matches!(
        backend,
        sea_orm::DbBackend::Postgres | sea_orm::DbBackend::Sqlite
    ) {
        return Err(sea_orm::DbErr::Custom(
            "RBAC role mutation requires PostgreSQL or SQLite".to_string(),
        ));
    }
    let mut index = 0;
    let sql = sql
        .chars()
        .map(|ch| {
            if ch == '?' {
                index += 1;
                match backend {
                    sea_orm::DbBackend::Postgres => format!("${}", index),
                    _ => format!("?{}", index),
                }
            } else {
                ch.to_string()
            }
        })
        .collect::<String>();
    Ok(sea_orm::Statement::from_sql_and_values(
        backend, sql, values,
    ))
}

/// Read the complete tenant membership set, rather than only its effective role.
pub async fn has_exact_tenant_role_assignment_on<C: sea_orm::ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    user_id: Uuid,
    requested_role: &UserRole,
) -> Result<bool, RbacRolePersistenceError> {
    validate_identity("tenant_id", tenant_id)?;
    validate_identity("target_user_id", user_id)?;
    let rows = db.query_all_raw(role_statement(
        db,
        "SELECT r.slug, r.is_system FROM user_roles ur JOIN roles r ON r.id = ur.role_id JOIN users u ON u.id = ur.user_id AND u.tenant_id = r.tenant_id WHERE ur.user_id = ? AND r.tenant_id = ?",
        vec![user_id.into(), tenant_id.into()],
    )?).await?;
    Ok(rows.len() == 1
        && rows[0].try_get::<String>("", "slug")? == requested_role.to_string()
        && rows[0].try_get::<bool>("", "is_system")?)
}

/// Serialize continuity checks on the tenant's canonical administrator role.
/// The transaction owner must retain this lock through its user/relation write.
pub async fn count_remaining_active_super_admins_on(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    target_user_id: Uuid,
) -> Result<u64, RbacRolePersistenceError> {
    use sea_orm::ConnectionTrait;
    validate_identity("tenant_id", tenant_id)?;
    validate_identity("target_user_id", target_user_id)?;
    // Public callers can reach this coordinator without the role-union
    // helper. A held row lock is not permission to wait on a table upgrade.
    crate::role_grant_revision::reserve_role_write_mode_on(db).await?;
    if db.get_database_backend() == sea_orm::DbBackend::Postgres {
        // The coordinator already owns (or is about to write) a role row.
        // Never wait on a later table read while retaining that authority.
        db.execute_unprepared("LOCK TABLE users, user_roles IN ACCESS SHARE MODE NOWAIT")
            .await?;
        // A standalone caller may not have acquired the canonical role
        // union yet. Fence the exact coordinator without a late row wait.
        db.query_one_raw(role_statement(
            db,
            "SELECT id FROM roles WHERE tenant_id = ? AND slug = ? AND is_system = TRUE FOR UPDATE NOWAIT",
            vec![tenant_id.into(), UserRole::SuperAdmin.to_string().into()],
        )?)
        .await?
        .ok_or(RbacRolePersistenceError::InconsistentAuthority)?;
    }
    let sql = match db.get_database_backend() {
        sea_orm::DbBackend::Postgres | sea_orm::DbBackend::Sqlite => {
            // A row lock alone does not invalidate an older REPEATABLE READ
            // snapshot of the membership/status set. Write the coordinator
            // even when its logical value is unchanged; a stale snapshot
            // must abort rather than count previously active administrators.
            "UPDATE roles SET updated_at = updated_at WHERE tenant_id = ? AND slug = ? AND is_system = TRUE RETURNING id"
        }
        _ => {
            return Err(sea_orm::DbErr::Custom(
                "RBAC continuity requires PostgreSQL or SQLite".to_string(),
            )
            .into());
        }
    };
    let role = db
        .query_one_raw(role_statement(
            db,
            sql,
            vec![tenant_id.into(), UserRole::SuperAdmin.to_string().into()],
        )?)
        .await?
        .ok_or(RbacRolePersistenceError::InconsistentAuthority)?;
    let role_id: Uuid = role.try_get("", "id")?;
    let row = db.query_one_raw(role_statement(
        db,
        "SELECT COUNT(*) AS remaining FROM users u WHERE u.tenant_id = ? AND u.id <> ? AND u.status = 'active' AND EXISTS (SELECT 1 FROM user_roles ur WHERE ur.user_id = u.id AND ur.role_id = ?)",
        vec![tenant_id.into(), target_user_id.into(), role_id.into()],
    )?).await?.ok_or(RbacRolePersistenceError::InconsistentAuthority)?;
    let remaining: i64 = row.try_get("", "remaining")?;
    u64::try_from(remaining).map_err(|_| {
        sea_orm::DbErr::Custom("RBAC administrator count is negative".to_string()).into()
    })
}

#[derive(Clone, Debug)]
pub struct RbacUserRoleMutationRequest {
    pub tenant_id: Uuid,
    pub actor_id: Uuid,
    pub actor_tenant_id: Uuid,
    pub actor_role: UserRole,
    pub target_user_id: Uuid,
    pub requested_role: UserRole,
    pub resulting_status: Option<UserStatus>,
}

/// Build the role plan from owner-read facts under the host's transaction.
/// Actor authority is bound to the authenticated request by the host.
pub async fn plan_persisted_user_role_mutation_on(
    db: &sea_orm::DatabaseTransaction,
    request: RbacUserRoleMutationRequest,
) -> Result<RbacRoleMutationOutcome, RbacRolePersistenceError> {
    validate_identity("actor_id", request.actor_id)?;
    validate_identity("actor_tenant_id", request.actor_tenant_id)?;
    if request.actor_tenant_id != request.tenant_id {
        return Err(RbacRoleMutationPolicyError::ActorTenantMismatch.into());
    }
    let target_status =
        lock_target_authority_on(db, request.tenant_id, request.target_user_id).await?;
    lock_existing_target_role_set_on(
        db,
        request.tenant_id,
        request.target_user_id,
        &request.requested_role.to_string(),
    )
    .await?;
    let permissions =
        crate::resolve_persisted_permissions_on(db, &request.tenant_id, &request.target_user_id)
            .await?;
    let memberships =
        load_tenant_role_memberships_on(db, request.tenant_id, request.target_user_id).await?;
    let target_role = most_privileged_persisted_role(&memberships, &permissions);
    let resulting_status = request
        .resulting_status
        .unwrap_or_else(|| target_status.clone());
    let holds_super_admin =
        holds_canonical_super_admin_on(db, request.tenant_id, request.target_user_id).await?;
    let removes_active_super_admin = holds_super_admin
        && target_status == UserStatus::Active
        && (request.requested_role != UserRole::SuperAdmin
            || resulting_status != UserStatus::Active);
    let remaining_active_super_admins = if removes_active_super_admin {
        count_remaining_active_super_admins_on(db, request.tenant_id, request.target_user_id)
            .await?
    } else {
        0
    };
    let assignment_is_exact = has_exact_tenant_role_assignment_on(
        db,
        request.tenant_id,
        request.target_user_id,
        &request.requested_role,
    )
    .await?;
    Ok(plan_user_role_mutation_with_membership(
        RbacRoleMutationFacts {
            tenant_id: request.tenant_id,
            actor_id: request.actor_id,
            actor_tenant_id: request.actor_tenant_id,
            actor_role: request.actor_role,
            target_user_id: request.target_user_id,
            target_tenant_id: request.tenant_id,
            target_role,
            target_status,
            requested_role: request.requested_role,
            resulting_status,
            assignment_is_exact,
            remaining_active_super_admins,
        },
        holds_super_admin,
    )?)
}

async fn lock_target_authority_on(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<UserStatus, RbacRolePersistenceError> {
    use sea_orm::ConnectionTrait;
    validate_identity("tenant_id", tenant_id)?;
    validate_identity("target_user_id", user_id)?;
    let sql = match db.get_database_backend() {
        sea_orm::DbBackend::Postgres => {
            "SELECT status FROM users WHERE id = ? AND tenant_id = ? FOR UPDATE"
        }
        sea_orm::DbBackend::Sqlite => {
            "UPDATE users SET updated_at = updated_at WHERE id = ? AND tenant_id = ? RETURNING status"
        }
        _ => {
            return Err(sea_orm::DbErr::Custom(
                "RBAC user mutation requires PostgreSQL or SQLite".to_string(),
            )
            .into());
        }
    };
    let row = db
        .query_one_raw(role_statement(
            db,
            sql,
            vec![user_id.into(), tenant_id.into()],
        )?)
        .await?
        .ok_or(RbacRolePersistenceError::TargetNotFound)?;
    match row.try_get::<String>("", "status")?.as_str() {
        "active" => Ok(UserStatus::Active),
        "inactive" => Ok(UserStatus::Inactive),
        "banned" => Ok(UserStatus::Banned),
        _ => Err(RbacRolePersistenceError::InconsistentAuthority),
    }
}

/// Standalone writers reuse the host's existing UUID-ordered role union.
/// SQLite already owns the write fence from lock_target_authority_on.
async fn lock_existing_target_role_set_on(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    user_id: Uuid,
    requested_slug: &str,
) -> Result<bool, RbacRolePersistenceError> {
    use sea_orm::ConnectionTrait;
    if db.get_database_backend() == sea_orm::DbBackend::Postgres {
        return Ok(crate::lock_user_admin_role_grants_on(
            db,
            tenant_id,
            user_id,
            Some(user_id),
            Some(requested_slug),
        )
        .await?
        .is_some());
    }
    Ok(true)
}

/// Validate removal, role demotion, and status changes against current persisted
/// authority inside the same transaction that applies the host-owned user change.
pub async fn ensure_user_authority_continuity_on(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    user_id: Uuid,
    change: &RbacUserAuthorityChange,
) -> Result<(), RbacRolePersistenceError> {
    let active = lock_target_authority_on(db, tenant_id, user_id).await? == UserStatus::Active;
    let remains = !change.deleting
        && change
            .role
            .as_ref()
            .is_none_or(|role| role == &UserRole::SuperAdmin)
        && change
            .status
            .as_ref()
            .is_none_or(|status| status == &UserStatus::Active);
    if !active || remains {
        return Ok(());
    }
    // Status-only and deletion callers need the same role union as
    // replacement callers before inspecting the canonical membership.
    lock_existing_target_role_set_on(db, tenant_id, user_id, &UserRole::SuperAdmin.to_string())
        .await?;
    if holds_canonical_super_admin_on(db, tenant_id, user_id).await?
        && count_remaining_active_super_admins_on(db, tenant_id, user_id).await? == 0
    {
        return Err(RbacRoleMutationPolicyError::LastActiveSuperAdmin.into());
    }
    Ok(())
}

async fn holds_canonical_super_admin_on<C: sea_orm::ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<bool, RbacRolePersistenceError> {
    let membership = db.query_one_raw(role_statement(
        db,
        "SELECT r.id FROM roles r JOIN user_roles ur ON ur.role_id = r.id JOIN users u ON u.id = ur.user_id AND u.tenant_id = r.tenant_id WHERE r.tenant_id = ? AND r.slug = ? AND r.is_system = TRUE AND u.id = ?",
        vec![tenant_id.into(), UserRole::SuperAdmin.to_string().into(), user_id.into()],
    )?).await?;
    Ok(membership.is_some())
}

/// Observe whether this target must retain its active super-admin membership.
pub async fn is_last_active_super_admin_on<C: sea_orm::ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<bool, RbacRolePersistenceError> {
    let row = db
        .query_one_raw(role_statement(
            db,
            "SELECT EXISTS (
            SELECT 1 FROM roles r JOIN user_roles m ON m.role_id = r.id
            JOIN users u ON u.id = m.user_id AND u.tenant_id = r.tenant_id
            WHERE r.tenant_id = ? AND r.slug = 'super_admin' AND r.is_system = TRUE
              AND u.id = ? AND u.status = 'active'
              AND NOT EXISTS (
                  SELECT 1 FROM users peer JOIN user_roles pm ON pm.user_id = peer.id
                  WHERE peer.tenant_id = r.tenant_id AND peer.id <> u.id
                    AND peer.status = 'active' AND pm.role_id = r.id
              )
         ) AS last_admin",
            vec![tenant_id.into(), user_id.into()],
        )?)
        .await?
        .ok_or(RbacRolePersistenceError::InconsistentAuthority)?;
    Ok(row.try_get("", "last_admin")?)
}

// All callers use the tenant-bound role alias r. Keep the read predicate
// shared across the advisory picker, locked delegation, and account changes.
const HAS_MODULE_ROLE_GRANTS: &str = "(EXISTS (
    SELECT 1 FROM rbac_artifact_role_permissions g
    WHERE g.role_id = r.id AND g.tenant_id = r.tenant_id
) OR EXISTS (
    SELECT 1 FROM rbac_native_role_permissions g
    WHERE g.role_id = r.id AND g.tenant_id = r.tenant_id
))";

/// Return the destinations protected by separately stored module grants,
/// and whether any of those grants currently protects an existing target user.
/// Advisory only: the writer independently fences these facts at commit.
pub async fn artifact_role_delegation_restrictions_on<C: sea_orm::ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    target_user_id: Option<Uuid>,
) -> Result<(std::collections::HashSet<Uuid>, bool), RbacRolePersistenceError> {
    if db.get_database_backend() == sea_orm::DbBackend::Postgres {
        let visible = db
            .query_one_raw(role_statement(
                db,
                "SELECT NOT row_security_active('users'::regclass)
                AND NOT row_security_active('roles'::regclass)
                AND NOT row_security_active('user_roles'::regclass)
                AND NOT row_security_active('rbac_artifact_role_permissions'::regclass)
                AND NOT row_security_active('rbac_native_role_permissions'::regclass) AS visible",
                vec![],
            )?)
            .await?
            .ok_or(RbacRolePersistenceError::InconsistentAuthority)?;
        if !visible.try_get::<bool>("", "visible")? {
            return Err(RbacRolePersistenceError::InconsistentAuthority);
        }
    }
    let rows = db
        .query_all_raw(role_statement(
            db,
            &format!(
                "SELECT r.id, EXISTS (
            SELECT 1 FROM user_roles m JOIN users u ON u.id = m.user_id
            WHERE m.role_id = r.id AND u.id = ? AND u.tenant_id = r.tenant_id
         ) AS protects_target
         FROM roles r
         WHERE r.tenant_id = ? AND {HAS_MODULE_ROLE_GRANTS}"
            ),
            vec![target_user_id.into(), tenant_id.into()],
        )?)
        .await?;
    let mut roles = std::collections::HashSet::new();
    let mut target_is_protected = false;
    for row in rows {
        roles.insert(row.try_get("", "id")?);
        target_is_protected |= row.try_get::<bool>("", "protects_target")?;
    }
    Ok((roles, target_is_protected))
}

/// Replace a persisted role within the caller's transaction. Returns false only
/// for an exact canonical single-role assignment. Host commit and invalidation
/// remain outside this owner operation.
pub async fn replace_persisted_user_role_on(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    user_id: Uuid,
    role: UserRole,
) -> Result<bool, RbacRolePersistenceError> {
    lock_target_authority_on(db, tenant_id, user_id).await?;
    // All existing role parents precede lazy built-in materialization.
    lock_existing_target_role_set_on(db, tenant_id, user_id, &role.to_string()).await?;
    if has_exact_tenant_role_assignment_on(db, tenant_id, user_id, &role).await? {
        return Ok(false);
    }
    ensure_user_authority_continuity_on(
        db,
        tenant_id,
        user_id,
        &RbacUserAuthorityChange {
            role: Some(role.clone()),
            ..Default::default()
        },
    )
    .await?;
    crate::RbacRoleAssignmentDbWriter::replace_role_on(db, tenant_id, user_id, role).await?;
    Ok(true)
}

/// Request to assign a tenant-persisted role (built-in defaults excluded)
/// identified by slug. Custom roles have no platform rank, so authority is
/// derived from the role's persisted permission set: an actor may only assign
/// a custom role whose grants fit entirely inside the actor's own effective
/// permissions.
#[derive(Clone, Debug)]
pub struct RbacCustomRoleAssignmentRequest {
    pub tenant_id: Uuid,
    pub actor_id: Uuid,
    pub actor_tenant_id: Uuid,
    pub actor_role: UserRole,
    pub actor_permissions: Vec<rustok_api::Permission>,
    pub target_user_id: Uuid,
    pub requested_role_slug: String,
    pub resulting_status: Option<UserStatus>,
}

/// A validated custom-role assignment. `previous_role_slug` is set only when
/// the target held exactly one tenant role before the change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RbacCustomRoleAssignmentPlan {
    tenant_id: Uuid,
    actor_id: Uuid,
    target_user_id: Uuid,
    role_id: Uuid,
    role_slug: String,
    previous_role_slug: Option<String>,
    change: RbacRoleMutationChange,
}

impl RbacCustomRoleAssignmentPlan {
    pub fn tenant_id(&self) -> Uuid {
        self.tenant_id
    }

    pub fn actor_id(&self) -> Uuid {
        self.actor_id
    }

    pub fn target_user_id(&self) -> Uuid {
        self.target_user_id
    }

    pub fn role_id(&self) -> Uuid {
        self.role_id
    }

    pub fn role_slug(&self) -> &str {
        &self.role_slug
    }

    pub fn previous_role_slug(&self) -> Option<&str> {
        self.previous_role_slug.as_deref()
    }

    pub fn change(&self) -> RbacRoleMutationChange {
        self.change
    }

    /// The sealed v1 event family is intentionally limited to canonical built-in
    /// role slugs. Custom-role changes use the host's transactional UserUpdated
    /// event and durable generation instead of manufacturing an invalid built-in
    /// role event.
    pub fn integration_event(
        &self,
        durable_generation: u64,
    ) -> Result<Option<RbacRoleMutationEvent>, RbacRoleMutationPolicyError> {
        if durable_generation == 0 {
            return Err(RbacRoleMutationPolicyError::InvalidDurableGeneration);
        }
        Ok(None)
    }
}

fn normalize_role_slug(slug: &str) -> String {
    slug.trim().to_lowercase()
}

async fn lock_role_row_on(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    slug: &str,
) -> Result<Option<Uuid>, RbacRolePersistenceError> {
    use sea_orm::ConnectionTrait;
    let sql = match db.get_database_backend() {
        sea_orm::DbBackend::Postgres => {
            // Callers can already hold actor/target user and ordered role
            // fences. Reserve the complete static grant-read table modes
            // before a late exact-role lock; row NOWAIT alone is insufficient.
            db.execute_unprepared("LOCK TABLE roles IN ROW SHARE MODE NOWAIT")
                .await?;
            db.execute_unprepared(
                "LOCK TABLE role_permissions, permissions IN ACCESS SHARE MODE NOWAIT",
            )
            .await?;
            "SELECT id FROM roles WHERE tenant_id = ? AND slug = ? LIMIT 1 FOR UPDATE NOWAIT"
        }
        sea_orm::DbBackend::Sqlite => {
            "UPDATE roles SET updated_at = updated_at WHERE tenant_id = ? AND slug = ? RETURNING id"
        }
        _ => {
            return Err(sea_orm::DbErr::Custom(
                "RBAC role mutation requires PostgreSQL or SQLite".to_string(),
            )
            .into());
        }
    };
    let row = db
        .query_one_raw(role_statement(
            db,
            sql,
            vec![tenant_id.into(), slug.to_string().into()],
        )?)
        .await?;
    match row {
        Some(row) => Ok(Some(row.try_get("", "id")?)),
        None => Ok(None),
    }
}

pub(crate) async fn load_tenant_role_memberships_on<C: sea_orm::ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<Vec<(Uuid, String)>, RbacRolePersistenceError> {
    let rows = db
        .query_all_raw(role_statement(
            db,
            "SELECT r.id, r.slug FROM user_roles ur JOIN roles r ON r.id = ur.role_id JOIN users u ON u.id = ur.user_id AND u.tenant_id = r.tenant_id WHERE u.id = ? AND u.tenant_id = ? ORDER BY r.slug",
            vec![user_id.into(), tenant_id.into()],
        )?)
        .await?;
    let mut memberships = Vec::with_capacity(rows.len());
    for row in rows {
        memberships.push((row.try_get("", "id")?, row.try_get("", "slug")?));
    }
    Ok(memberships)
}

pub async fn resolve_role_hierarchy_on<C: sea_orm::ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<UserRole, RbacRolePersistenceError> {
    validate_identity("tenant_id", tenant_id)?;
    validate_identity("target_user_id", user_id)?;
    let memberships = load_tenant_role_memberships_on(db, tenant_id, user_id).await?;
    let permissions = crate::resolve_persisted_permissions_on(db, &tenant_id, &user_id).await?;
    Ok(most_privileged_persisted_role(&memberships, &permissions))
}

/// Resolve hierarchy from an already admitted effective permission snapshot.
/// Built-in membership rank remains explicit; custom-role inference must never
/// consume dormant module grants or permissions outside the caller's scope.
pub async fn resolve_role_hierarchy_with_permissions_on<C: sea_orm::ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    user_id: Uuid,
    effective_permissions: &[rustok_api::Permission],
) -> Result<UserRole, RbacRolePersistenceError> {
    validate_identity("tenant_id", tenant_id)?;
    validate_identity("target_user_id", user_id)?;
    let memberships = load_tenant_role_memberships_on(db, tenant_id, user_id).await?;
    Ok(most_privileged_persisted_role(
        &memberships,
        effective_permissions,
    ))
}

/// Maximum number of users in a single bounded primary-role projection.
pub const MAX_ROLE_PROJECTION_USERS: usize = 100;

/// Resolve the primary persisted role of each existing user in this tenant.
/// A missing or foreign user is absent, whereas an existing user with no
/// tenant role memberships has the display label `customer`.
///
/// This is a read projection, not an authorization or membership check. The
/// host must admit the read before calling it. Membership and role tenant
/// identity are evaluated together in one database statement.
pub async fn resolve_persisted_role_slugs_on<C: sea_orm::ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    user_ids: &[Uuid],
) -> Result<HashMap<Uuid, String>, RbacRolePersistenceError> {
    validate_identity("tenant_id", tenant_id)?;
    if user_ids.len() > MAX_ROLE_PROJECTION_USERS {
        return Err(RbacRolePersistenceError::RoleProjectionBatchTooLarge);
    }
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    for &user_id in user_ids {
        validate_identity("target_user_id", user_id)?;
    }

    let placeholders = vec!["?"; user_ids.len()].join(", ");
    let sql = format!(
        "SELECT u.id AS user_id, r.slug
         FROM users u
         LEFT JOIN user_roles ur ON ur.user_id = u.id
         LEFT JOIN roles r ON r.id = ur.role_id AND r.tenant_id = u.tenant_id
         WHERE u.tenant_id = ? AND u.id IN ({placeholders})"
    );
    let values = std::iter::once(tenant_id)
        .chain(user_ids.iter().copied())
        .map(sea_orm::Value::from)
        .collect();
    let rows = db.query_all_raw(role_statement(db, &sql, values)?).await?;
    let mut memberships: HashMap<Uuid, Vec<String>> = HashMap::new();
    for row in rows {
        let user_id = row.try_get("", "user_id")?;
        let slugs = memberships.entry(user_id).or_default();
        if let Some(slug) = row.try_get::<Option<String>>("", "slug")? {
            slugs.push(slug);
        }
    }
    Ok(memberships
        .into_iter()
        .map(|(user_id, slugs)| (user_id, primary_persisted_role_slug(slugs)))
        .collect())
}

/// Resolve the exact primary persisted slug for an already scoped user.
/// Retains the single-user adapter's historical display fallback to `customer`.
pub async fn resolve_persisted_role_slug_on<C: sea_orm::ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<String, RbacRolePersistenceError> {
    let mut roles = resolve_persisted_role_slugs_on(db, tenant_id, &[user_id]).await?;
    Ok(roles
        .remove(&user_id)
        .unwrap_or_else(|| UserRole::Customer.to_string()))
}

fn primary_persisted_role_slug(slugs: Vec<String>) -> String {
    let mut best_builtin: Option<(u8, String)> = None;
    let mut best_custom: Option<String> = None;
    for slug in slugs {
        if let Ok(builtin) = slug.parse::<UserRole>() {
            let r = builtin.privilege_rank();
            if best_builtin.as_ref().is_none_or(|(best_rank, best_slug)| {
                r > *best_rank || (r == *best_rank && slug < *best_slug)
            }) {
                best_builtin = Some((r, slug));
            }
        } else if best_custom.as_ref().is_none_or(|best| slug < *best) {
            best_custom = Some(slug);
        }
    }

    best_builtin
        .map(|(_, slug)| slug)
        .or(best_custom)
        .unwrap_or_else(|| UserRole::Customer.to_string())
}

fn most_privileged_persisted_role(
    memberships: &[(Uuid, String)],
    permissions: &[rustok_api::Permission],
) -> UserRole {
    fn rank(role: &UserRole) -> u8 {
        match role {
            UserRole::Customer => 0,
            UserRole::Manager => 1,
            UserRole::Admin => 2,
            UserRole::SuperAdmin => 3,
        }
    }

    let mut effective = rustok_core::infer_user_role_from_permissions(permissions);
    for (_, slug) in memberships {
        if let Ok(persisted) = slug.parse::<UserRole>()
            && rank(&persisted) > rank(&effective)
        {
            effective = persisted;
        }
    }
    effective
}

async fn load_role_permissions_on<C: sea_orm::ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    role_id: Uuid,
) -> Result<Vec<rustok_api::Permission>, RbacRolePersistenceError> {
    let rows = db
        .query_all_raw(role_statement(
            db,
            "SELECT p.resource, p.action FROM role_permissions rp JOIN permissions p ON p.id = rp.permission_id WHERE rp.role_id = ? AND p.tenant_id = ?",
            vec![role_id.into(), tenant_id.into()],
        )?)
        .await?;
    let mut permissions = Vec::with_capacity(rows.len());
    for row in rows {
        // Persisted resource and action are separate typed fields, not a
        // transport permission string. Use the same decoder as runtime reads.
        let permission = crate::services::relation_permission_resolver::decode_permission(&row)
            .map_err(|error| match error {
                sea_orm::DbErr::Type(_) => RbacRolePersistenceError::InconsistentAuthority,
                other => RbacRolePersistenceError::Database(other),
            })?;
        permissions.push(permission);
    }
    Ok(permissions)
}

pub fn has_artifact_administration_authority(
    principal_kind: Option<rustok_api::AuthPrincipalKind>,
    admitted_permissions: &[rustok_api::Permission],
    live_permissions: &[rustok_api::Permission],
) -> bool {
    let required = rustok_api::Permission::MODULES_MANAGE;
    principal_kind == Some(rustok_api::AuthPrincipalKind::DirectUser)
        && crate::has_effective_permission_in_set(admitted_permissions, &required)
        && crate::has_effective_permission_in_set(live_permissions, &required)
}

/// A role fence alone cannot refresh an older repeatable-read snapshot:
/// artifact grants do not increment the static role revision. Never infer
/// absence from an incomplete view of any participating relation.
async fn ensure_module_grant_visibility_on(
    tx: &sea_orm::DatabaseTransaction,
    include_memberships: bool,
) -> Result<(), RbacRolePersistenceError> {
    use sea_orm::{ConnectionTrait, DbBackend};
    match tx.get_database_backend() {
        DbBackend::Sqlite => return Ok(()),
        DbBackend::Postgres => {}
        _ => {
            return Err(sea_orm::DbErr::Custom(
                "RBAC module grant administration requires PostgreSQL or SQLite".into(),
            )
            .into());
        }
    }
    // The host has already acquired its ordered user and role fences.
    // Avoid waiting for a conflicting table lock while holding those rows.
    let (lock, visibility) = if include_memberships {
        (
            "LOCK TABLE users, user_roles, roles, rbac_artifact_role_permissions, rbac_native_role_permissions IN ACCESS SHARE MODE NOWAIT",
            "SELECT current_setting('transaction_isolation') = 'read committed' AND NOT row_security_active('users'::regclass) AND NOT row_security_active('user_roles'::regclass) AND NOT row_security_active('roles'::regclass) AND NOT row_security_active('rbac_artifact_role_permissions'::regclass) AND NOT row_security_active('rbac_native_role_permissions'::regclass) AS safe",
        )
    } else {
        (
            "LOCK TABLE roles, rbac_artifact_role_permissions, rbac_native_role_permissions IN ACCESS SHARE MODE NOWAIT",
            "SELECT current_setting('transaction_isolation') = 'read committed' AND NOT row_security_active('roles'::regclass) AND NOT row_security_active('rbac_artifact_role_permissions'::regclass) AND NOT row_security_active('rbac_native_role_permissions'::regclass) AS safe",
        )
    };
    tx.execute_unprepared(lock).await?;
    let row = tx
        .query_one_raw(role_statement(tx, visibility, vec![])?)
        .await?
        .ok_or(RbacRolePersistenceError::InconsistentAuthority)?;
    if !row.try_get::<bool>("", "safe")? {
        return Err(sea_orm::DbErr::Custom(
            "RBAC module grant administration requires current and complete grant visibility"
                .into(),
        )
        .into());
    }
    Ok(())
}

/// Check separately stored artifact and native module grants before delegating a role.
///
/// The host must already hold the exact destination role in its ordered
/// role lock set (SQLite: writer fence) and retain it through the effect.
/// Artifact and native grant mutations must take that same role fence. Only an authenticated
/// direct session with both admitted and live modules:manage may delegate
/// such grants. Invitations pass no direct-session authority: their binding
/// witnesses only static grants, not dynamic module grants.
pub async fn ensure_role_artifact_delegation_on(
    tx: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    role_slug: &str,
    principal_kind: Option<rustok_api::AuthPrincipalKind>,
    admitted_permissions: &[rustok_api::Permission],
    live_permissions: &[rustok_api::Permission],
) -> Result<(), RbacRolePersistenceError> {
    use sea_orm::ConnectionTrait;
    validate_identity("tenant_id", tenant_id)?;
    if has_artifact_administration_authority(principal_kind, admitted_permissions, live_permissions)
    {
        return Ok(());
    }
    ensure_module_grant_visibility_on(tx, false).await?;
    let row = tx
        .query_one_raw(role_statement(
            tx,
            &format!("SELECT {HAS_MODULE_ROLE_GRANTS} AS has_grants FROM roles r WHERE r.tenant_id = ? AND r.slug = ?"),
            vec![tenant_id.into(), role_slug.to_owned().into()],
        )?)
        .await?
        .ok_or_else(|| RbacRolePersistenceError::RoleNotFound(role_slug.to_owned()))?;
    if row.try_get::<bool>("", "has_grants")? {
        return Err(RbacRoleMutationPolicyError::ArtifactRoleDelegationForbidden.into());
    }
    Ok(())
}

/// Protect the current holder of dynamic authority, not only the requested
/// destination role. Administrative account mutation can transfer credentials,
/// activate dormant authority or remove an existing privileged membership.
/// The host must hold the exact target user and all its tenant membership
/// roles (SQLite: writer fence) until the account effect commits.
pub async fn ensure_user_artifact_management_on(
    tx: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    user_id: Uuid,
    principal_kind: Option<rustok_api::AuthPrincipalKind>,
    admitted_permissions: &[rustok_api::Permission],
    live_permissions: &[rustok_api::Permission],
) -> Result<(), RbacRolePersistenceError> {
    use sea_orm::ConnectionTrait;
    validate_identity("tenant_id", tenant_id)?;
    validate_identity("target_user_id", user_id)?;
    if has_artifact_administration_authority(principal_kind, admitted_permissions, live_permissions)
    {
        return Ok(());
    }
    ensure_module_grant_visibility_on(tx, true).await?;
    let row = tx
        .query_one_raw(role_statement(
            tx,
            &format!("SELECT EXISTS (SELECT 1 FROM user_roles membership JOIN roles r ON r.id = membership.role_id AND r.tenant_id = u.tenant_id WHERE membership.user_id = u.id AND {HAS_MODULE_ROLE_GRANTS}) AS has_grants FROM users u WHERE u.tenant_id = ? AND u.id = ?"),
            vec![tenant_id.into(), user_id.into()],
        )?)
        .await?
        .ok_or(RbacRolePersistenceError::TargetNotFound)?;
    if row.try_get::<bool>("", "has_grants")? {
        return Err(RbacRoleMutationPolicyError::ArtifactUserManagementForbidden.into());
    }
    Ok(())
}

/// Validate a persisted role's current static grants against the request authority
/// before assigning or delegating it. Built-in roles are tenant records too:
/// their grant set may have been edited, so checking only the canonical seed
/// permissions would let an actor assign persisted grants it does not hold.
/// Missing built-in rows use their canonical seed set, matching the bootstrap
/// writer; missing custom roles fail closed.
pub async fn validate_persisted_role_grant_on(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    actor_permissions: &[rustok_api::Permission],
    requested_role_slug: &str,
) -> Result<String, RbacRolePersistenceError> {
    validate_identity("tenant_id", tenant_id)?;
    let slug = normalize_role_slug(requested_role_slug);
    let builtin_role = slug.parse::<UserRole>().ok();
    let permissions = match lock_role_row_on(db, tenant_id, &slug).await? {
        Some(role_id) => load_role_permissions_on(db, tenant_id, role_id).await?,
        None => match builtin_role.as_ref() {
            Some(role) => rustok_core::Rbac::permissions_for_role(role)
                .iter()
                .copied()
                .collect(),
            None => return Err(RbacRolePersistenceError::RoleNotFound(slug)),
        },
    };

    require_persisted_role_grants(&slug, actor_permissions, permissions)?;
    Ok(slug)
}

/// Apply the persisted-grant ceiling to an already observed role grant set.
/// The authoritative writer supplies grants read under its role fence.
pub fn require_persisted_role_grants(
    slug: &str,
    actor_permissions: &[rustok_api::Permission],
    permissions: impl IntoIterator<Item = rustok_api::Permission>,
) -> Result<(), RbacRoleMutationPolicyError> {
    let builtin_role = slug.parse::<UserRole>().ok();
    for permission in permissions {
        // Customer is the baseline role granted by users:create. Preserve that
        // exception for its canonical seed grants, but never let an edited
        // customer role smuggle in additional permissions.
        if builtin_role.as_ref() == Some(&UserRole::Customer)
            && rustok_core::Rbac::permissions_for_role(&UserRole::Customer).contains(&permission)
        {
            continue;
        }
        if !crate::has_effective_permission_in_set(actor_permissions, &permission) {
            return match builtin_role {
                Some(role) => {
                    Err(RbacRoleMutationPolicyError::RequestAuthorityCeiling { role, permission })
                }
                None => Err(RbacRoleMutationPolicyError::CustomRequestAuthorityCeiling {
                    role_slug: slug.to_owned(),
                    permission,
                }),
            };
        }
    }

    Ok(())
}

/// Validate that an actor may grant a custom role in the future (invite
/// issuance, where no target user exists yet): the role must exist in
/// the tenant and every permission it carries must be inside the
/// actor's effective set — the same authority ceiling
/// `plan_persisted_custom_role_assignment_on` enforces at assignment
/// time. Returns the normalized slug.
pub async fn validate_custom_role_grant_on(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    actor_role: &UserRole,
    actor_permissions: &[rustok_api::Permission],
    requested_role_slug: &str,
) -> Result<String, RbacRolePersistenceError> {
    let slug = normalize_role_slug(requested_role_slug);
    if slug.parse::<UserRole>().is_ok() {
        return Err(RbacRoleMutationPolicyError::BuiltInRoleRequiresCanonicalPath(slug).into());
    }
    if *actor_role == UserRole::Customer {
        return Err(RbacRoleMutationPolicyError::CannotAssignPeerOrHigherRole.into());
    }
    validate_persisted_role_grant_on(db, tenant_id, actor_permissions, &slug).await
}

/// Build the custom-role assignment plan from owner-read facts under the
/// host's transaction. Returns `Ok(None)` when the target already holds
/// exactly the requested role (no-op: no event, no generation advance).
pub async fn plan_persisted_custom_role_assignment_on(
    db: &sea_orm::DatabaseTransaction,
    request: RbacCustomRoleAssignmentRequest,
) -> Result<Option<RbacCustomRoleAssignmentPlan>, RbacRolePersistenceError> {
    validate_identity("tenant_id", request.tenant_id)?;
    validate_identity("actor_id", request.actor_id)?;
    validate_identity("actor_tenant_id", request.actor_tenant_id)?;
    validate_identity("target_user_id", request.target_user_id)?;
    if request.actor_tenant_id != request.tenant_id {
        return Err(RbacRoleMutationPolicyError::ActorTenantMismatch.into());
    }

    let slug = normalize_role_slug(&request.requested_role_slug);
    if slug.parse::<UserRole>().is_ok() {
        return Err(RbacRoleMutationPolicyError::BuiltInRoleRequiresCanonicalPath(slug).into());
    }
    if request.actor_role == UserRole::Customer {
        return Err(RbacRoleMutationPolicyError::CannotAssignPeerOrHigherRole.into());
    }

    let target_status =
        lock_target_authority_on(db, request.tenant_id, request.target_user_id).await?;
    if !lock_existing_target_role_set_on(db, request.tenant_id, request.target_user_id, &slug)
        .await?
    {
        return Err(RbacRolePersistenceError::RoleNotFound(slug));
    }
    let role_id = lock_role_row_on(db, request.tenant_id, &slug)
        .await?
        .ok_or_else(|| RbacRolePersistenceError::RoleNotFound(slug.clone()))?;

    // Authority ceiling: the actor may only hand out grants it effectively
    // holds itself. This is the custom-role analogue of
    // `require_request_role_grant` for built-in roles.
    require_persisted_role_grants(
        &slug,
        &request.actor_permissions,
        load_role_permissions_on(db, request.tenant_id, role_id).await?,
    )?;

    let target_permissions =
        crate::resolve_persisted_permissions_on(db, &request.tenant_id, &request.target_user_id)
            .await?;
    let memberships =
        load_tenant_role_memberships_on(db, request.tenant_id, request.target_user_id).await?;
    let target_role = most_privileged_persisted_role(&memberships, &target_permissions);
    require_user_management(
        request.actor_id,
        request.target_user_id,
        &request.actor_role,
        &target_role,
    )?;

    if memberships.len() == 1 && memberships[0].0 == role_id {
        return Ok(None);
    }

    // Continuity: replacing the membership of an active super administrator
    // removes them from the active administrator set by definition here (the
    // requested role is never `super_admin` on this path).
    let holds_super_admin =
        holds_canonical_super_admin_on(db, request.tenant_id, request.target_user_id).await?;
    if holds_super_admin
        && target_status == UserStatus::Active
        && count_remaining_active_super_admins_on(db, request.tenant_id, request.target_user_id)
            .await?
            == 0
    {
        return Err(RbacRoleMutationPolicyError::LastActiveSuperAdmin.into());
    }

    let (previous_role_slug, change) = if memberships.len() == 1 {
        (
            Some(memberships[0].1.clone()),
            RbacRoleMutationChange::RoleReplaced,
        )
    } else {
        (None, RbacRoleMutationChange::AssignmentRepaired)
    };
    Ok(Some(RbacCustomRoleAssignmentPlan {
        tenant_id: request.tenant_id,
        actor_id: request.actor_id,
        target_user_id: request.target_user_id,
        role_id,
        role_slug: slug,
        previous_role_slug,
        change,
    }))
}

/// Replace a persisted role by slug within the caller's transaction. Returns
/// false only for an exact single-role assignment. Any tenant role may be
/// assigned this way, but built-in slugs should normally go through the
/// canonical planning path; this writer re-checks continuity itself so it is
/// safe to call standalone.
pub async fn replace_persisted_user_role_by_slug_on(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    user_id: Uuid,
    role_slug: &str,
) -> Result<bool, RbacRolePersistenceError> {
    use sea_orm::ConnectionTrait;
    validate_identity("tenant_id", tenant_id)?;
    validate_identity("target_user_id", user_id)?;
    let slug = normalize_role_slug(role_slug);
    let target_status = lock_target_authority_on(db, tenant_id, user_id).await?;
    if !lock_existing_target_role_set_on(db, tenant_id, user_id, &slug).await? {
        return Err(RbacRolePersistenceError::RoleNotFound(slug));
    }
    let role_id = lock_role_row_on(db, tenant_id, &slug)
        .await?
        .ok_or_else(|| RbacRolePersistenceError::RoleNotFound(slug.clone()))?;
    let memberships = load_tenant_role_memberships_on(db, tenant_id, user_id).await?;
    if memberships.len() == 1 && memberships[0].0 == role_id {
        return Ok(false);
    }
    let holds_super_admin = holds_canonical_super_admin_on(db, tenant_id, user_id).await?;
    if holds_super_admin
        && slug != UserRole::SuperAdmin.to_string()
        && target_status == UserStatus::Active
        && count_remaining_active_super_admins_on(db, tenant_id, user_id).await? == 0
    {
        return Err(RbacRoleMutationPolicyError::LastActiveSuperAdmin.into());
    }
    crate::RbacRoleAssignmentDbWriter::remove_tenant_role_assignments_on(db, tenant_id, user_id)
        .await?;
    db.execute_raw(role_statement(
        db,
        "INSERT INTO user_roles (id, user_id, role_id) VALUES (?, ?, ?) ON CONFLICT (user_id, role_id) DO NOTHING",
        vec![rustok_core::generate_id().into(), user_id.into(), role_id.into()],
    )?)
    .await?;
    // Verify the exact locked destination and absence of old memberships
    // before the host publishes a role event or acknowledges a generation.
    let final_memberships = load_tenant_role_memberships_on(db, tenant_id, user_id).await?;
    if final_memberships.len() != 1 || final_memberships[0].0 != role_id {
        return Err(crate::RbacRoleAssignmentError::MissingPersistedRecord(
            "exact tenant role assignment",
        )
        .into());
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_events::{RBAC_EVENT_USER_ROLE_ASSIGNMENT_REPAIRED, RBAC_EVENT_USER_ROLE_REPLACED};

    #[test]
    fn preview_and_write_grant_ceiling_preserve_only_customer_baseline() {
        use rustok_api::Permission;

        let baseline = rustok_core::Rbac::permissions_for_role(&UserRole::Customer);
        assert!(!baseline.is_empty());
        assert!(require_persisted_role_grants("customer", &[], baseline.iter().copied()).is_ok());
        assert!(matches!(
            require_persisted_role_grants("customer", &[], [Permission::MODULES_MANAGE]),
            Err(RbacRoleMutationPolicyError::RequestAuthorityCeiling {
                role: UserRole::Customer,
                ..
            })
        ));
        assert!(matches!(
            require_persisted_role_grants("tenant-editor", &[], baseline.iter().copied()),
            Err(RbacRoleMutationPolicyError::CustomRequestAuthorityCeiling { .. })
        ));
    }

    #[tokio::test]
    async fn primary_role_batch_matches_single_reads_and_preserves_tenant_scope() {
        use sea_orm::{ConnectionTrait, Database};

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE users (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL);
             CREATE TABLE roles (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, slug TEXT NOT NULL);
             CREATE TABLE user_roles (user_id BLOB NOT NULL, role_id BLOB NOT NULL);",
        )
        .await
        .unwrap();

        let tenant = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        let custom_only = Uuid::new_v4();
        let mixed = Uuid::new_v4();
        let without_role = Uuid::new_v4();
        let foreign = Uuid::new_v4();
        for (user, owner) in [
            (custom_only, tenant),
            (mixed, tenant),
            (without_role, tenant),
            (foreign, other_tenant),
        ] {
            db.execute_raw(
                role_statement(
                    &db,
                    "INSERT INTO users VALUES (?, ?)",
                    vec![user.into(), owner.into()],
                )
                .unwrap(),
            )
            .await
            .unwrap();
        }

        for (owner, slug, users) in [
            (tenant, "z-editor", vec![custom_only, mixed]),
            (tenant, "a-editor", vec![custom_only, mixed]),
            (tenant, "customer", vec![mixed]),
            (tenant, "manager", vec![mixed]),
            (
                other_tenant,
                "super_admin",
                vec![mixed, without_role, foreign],
            ),
        ] {
            let role = Uuid::new_v4();
            db.execute_raw(
                role_statement(
                    &db,
                    "INSERT INTO roles VALUES (?, ?, ?)",
                    vec![role.into(), owner.into(), slug.into()],
                )
                .unwrap(),
            )
            .await
            .unwrap();
            for user in users {
                db.execute_raw(
                    role_statement(
                        &db,
                        "INSERT INTO user_roles VALUES (?, ?)",
                        vec![user.into(), role.into()],
                    )
                    .unwrap(),
                )
                .await
                .unwrap();
            }
        }

        let roles = resolve_persisted_role_slugs_on(
            &db,
            tenant,
            &[
                custom_only,
                mixed,
                without_role,
                custom_only,
                foreign,
                Uuid::new_v4(),
            ],
        )
        .await
        .unwrap();
        assert_eq!(roles.len(), 3);
        for (id, expected) in [
            (custom_only, "a-editor"),
            (mixed, "manager"),
            (without_role, "customer"),
        ] {
            assert_eq!(roles.get(&id).map(String::as_str), Some(expected));
            assert_eq!(
                resolve_persisted_role_slug_on(&db, tenant, id)
                    .await
                    .unwrap(),
                expected
            );
        }
        assert!(!roles.contains_key(&foreign));
        assert!(
            resolve_persisted_role_slugs_on(&db, tenant, &[])
                .await
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            resolve_persisted_role_slugs_on(
                &db,
                tenant,
                &[custom_only; MAX_ROLE_PROJECTION_USERS + 1]
            )
            .await,
            Err(RbacRolePersistenceError::RoleProjectionBatchTooLarge)
        ));
    }

    #[tokio::test]
    async fn persisted_grant_validation_and_diagnostics_use_runtime_column_boundaries() {
        use rustok_api::Permission;
        use sea_orm::{ConnectionTrait, Database, TransactionTrait};

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE users (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL);
             CREATE TABLE roles (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, slug TEXT NOT NULL, is_system BOOLEAN NOT NULL, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
             CREATE TABLE user_roles (id BLOB PRIMARY KEY, user_id BLOB NOT NULL, role_id BLOB NOT NULL);
             CREATE TABLE permissions (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, resource TEXT NOT NULL, action TEXT NOT NULL);
             CREATE TABLE role_permissions (id BLOB PRIMARY KEY, role_id BLOB NOT NULL, permission_id BLOB NOT NULL);",
        ).await.unwrap();
        let tenant = Uuid::new_v4();
        let user = Uuid::new_v4();
        let role = Uuid::new_v4();
        let grant = Uuid::new_v4();
        let tx = db.begin().await.unwrap();
        for (sql, values) in [
            (
                "INSERT INTO users VALUES (?, ?)",
                vec![user.into(), tenant.into()],
            ),
            (
                "INSERT INTO roles (id, tenant_id, slug, is_system) VALUES (?, ?, 'manager', TRUE)",
                vec![role.into(), tenant.into()],
            ),
            (
                "INSERT INTO user_roles VALUES (?, ?, ?)",
                vec![Uuid::new_v4().into(), user.into(), role.into()],
            ),
            (
                "INSERT INTO permissions VALUES (?, ?, 'ai:providers', '*')",
                vec![grant.into(), tenant.into()],
            ),
            (
                "INSERT INTO role_permissions VALUES (?, ?, ?)",
                vec![Uuid::new_v4().into(), role.into(), grant.into()],
            ),
        ] {
            tx.execute_raw(role_statement(&tx, sql, values).unwrap())
                .await
                .unwrap();
        }
        let admitted = [Permission::AI_PROVIDERS_MANAGE];
        assert_eq!(
            crate::resolve_persisted_permissions_on(&tx, &tenant, &user)
                .await
                .unwrap(),
            admitted.to_vec()
        );
        assert_eq!(
            validate_persisted_role_grant_on(&tx, tenant, &admitted, "manager")
                .await
                .unwrap(),
            "manager"
        );
        tx.commit().await.unwrap();
        let valid = crate::load_consistency_stats(&db).await.unwrap();
        assert_eq!(valid.system_roles_with_permission_drift_total, 0);
        assert_eq!(valid.extra_system_role_permissions_total, 0);

        let tx = db.begin().await.unwrap();
        // This pair becomes a valid wire string if the column boundary is lost.
        tx.execute_raw(
            role_statement(
                &tx,
                "UPDATE permissions SET resource = 'ai', action = 'providers:manage' WHERE id = ?",
                vec![grant.into()],
            )
            .unwrap(),
        )
        .await
        .unwrap();
        assert!(
            crate::resolve_persisted_permissions_on(&tx, &tenant, &user)
                .await
                .is_err()
        );
        assert!(matches!(
            validate_persisted_role_grant_on(&tx, tenant, &admitted, "manager").await,
            Err(RbacRolePersistenceError::InconsistentAuthority)
        ));
        tx.commit().await.unwrap();
        let invalid = crate::load_consistency_stats(&db).await.unwrap();
        assert_eq!(invalid.system_roles_with_permission_drift_total, 1);
        assert_eq!(invalid.extra_system_role_permissions_total, 1);
        assert_eq!(invalid.missing_system_role_permissions_total, 0);
    }

    #[tokio::test]
    async fn artifact_user_management_checks_all_current_tenant_memberships() {
        use rustok_api::{AuthPrincipalKind, Permission};
        use sea_orm::{ConnectionTrait, Database, TransactionTrait};

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE users (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL);
             CREATE TABLE roles (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL);
             CREATE TABLE user_roles (user_id TEXT NOT NULL, role_id TEXT NOT NULL);
             CREATE TABLE rbac_artifact_role_permissions (tenant_id TEXT NOT NULL, role_id TEXT NOT NULL);
             CREATE TABLE rbac_native_role_permissions (tenant_id TEXT NOT NULL, role_id TEXT NOT NULL);",
        ).await.unwrap();
        let tenant = Uuid::new_v4();
        let foreign = Uuid::new_v4();
        let target = Uuid::new_v4();
        let ordinary = Uuid::new_v4();
        let plain_role = Uuid::new_v4();
        let dynamic_role = Uuid::new_v4();
        let foreign_role = Uuid::new_v4();
        let tx = db.begin().await.unwrap();
        for (sql, values) in [
            (
                "INSERT INTO users VALUES (?, ?)",
                vec![target.into(), tenant.into()],
            ),
            (
                "INSERT INTO users VALUES (?, ?)",
                vec![ordinary.into(), tenant.into()],
            ),
            (
                "INSERT INTO roles VALUES (?, ?)",
                vec![plain_role.into(), tenant.into()],
            ),
            (
                "INSERT INTO roles VALUES (?, ?)",
                vec![dynamic_role.into(), tenant.into()],
            ),
            (
                "INSERT INTO roles VALUES (?, ?)",
                vec![foreign_role.into(), foreign.into()],
            ),
            (
                "INSERT INTO user_roles VALUES (?, ?)",
                vec![target.into(), plain_role.into()],
            ),
            (
                "INSERT INTO user_roles VALUES (?, ?)",
                vec![target.into(), dynamic_role.into()],
            ),
            (
                "INSERT INTO user_roles VALUES (?, ?)",
                vec![ordinary.into(), plain_role.into()],
            ),
            // Deliberately malformed foreign membership is not tenant authority.
            (
                "INSERT INTO user_roles VALUES (?, ?)",
                vec![ordinary.into(), foreign_role.into()],
            ),
            (
                "INSERT INTO rbac_artifact_role_permissions VALUES (?, ?)",
                vec![tenant.into(), dynamic_role.into()],
            ),
            (
                "INSERT INTO rbac_artifact_role_permissions VALUES (?, ?)",
                vec![foreign.into(), foreign_role.into()],
            ),
        ] {
            tx.execute_raw(role_statement(&tx, sql, values).unwrap())
                .await
                .unwrap();
        }
        let modules = [Permission::MODULES_MANAGE];
        let users = [Permission::USERS_MANAGE];
        for (principal, admitted, live) in [
            (None, &modules[..], &modules[..]),
            (
                Some(AuthPrincipalKind::DelegatedUser),
                &modules[..],
                &modules[..],
            ),
            (Some(AuthPrincipalKind::Service), &modules[..], &modules[..]),
            (
                Some(AuthPrincipalKind::DirectUser),
                &users[..],
                &modules[..],
            ),
            (
                Some(AuthPrincipalKind::DirectUser),
                &modules[..],
                &users[..],
            ),
        ] {
            assert!(matches!(
                ensure_user_artifact_management_on(&tx, tenant, target, principal, admitted, live,)
                    .await,
                Err(RbacRolePersistenceError::Policy(
                    RbacRoleMutationPolicyError::ArtifactUserManagementForbidden
                ))
            ));
        }
        ensure_user_artifact_management_on(
            &tx,
            tenant,
            target,
            Some(AuthPrincipalKind::DirectUser),
            &modules,
            &modules,
        )
        .await
        .unwrap();
        ensure_user_artifact_management_on(
            &tx,
            tenant,
            ordinary,
            Some(AuthPrincipalKind::DirectUser),
            &users,
            &users,
        )
        .await
        .unwrap();
        assert!(matches!(
            ensure_user_artifact_management_on(&tx, foreign, target, None, &[], &[]).await,
            Err(RbacRolePersistenceError::TargetNotFound)
        ));
        // Removing the actual grant releases the extra administration gate.
        tx.execute_raw(
            role_statement(
                &tx,
                "DELETE FROM rbac_artifact_role_permissions WHERE tenant_id = ? AND role_id = ?",
                vec![tenant.into(), dynamic_role.into()],
            )
            .unwrap(),
        )
        .await
        .unwrap();
        ensure_user_artifact_management_on(&tx, tenant, target, None, &[], &[])
            .await
            .unwrap();
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn artifact_role_delegation_requires_both_direct_session_ceilings() {
        use rustok_api::{AuthPrincipalKind, Permission};
        use sea_orm::{ConnectionTrait, Database, TransactionTrait};

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE roles (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, slug TEXT NOT NULL, UNIQUE(tenant_id, slug));
             CREATE TABLE users (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL);
             CREATE TABLE user_roles (user_id BLOB NOT NULL, role_id BLOB NOT NULL);
             CREATE TABLE rbac_artifact_role_permissions (tenant_id BLOB NOT NULL, role_id BLOB NOT NULL);
             CREATE TABLE rbac_native_role_permissions (tenant_id BLOB NOT NULL, role_id BLOB NOT NULL);",
        ).await.unwrap();
        let tenant = Uuid::new_v4();
        let foreign = Uuid::new_v4();
        let role = Uuid::new_v4();
        let foreign_role = Uuid::new_v4();
        let clean_role = Uuid::new_v4();
        let tx = db.begin().await.unwrap();
        for (tenant_id, role_id, slug) in [
            (tenant, role, "editor"),
            (tenant, clean_role, "clean"),
            (foreign, foreign_role, "clean"),
        ] {
            tx.execute_raw(
                role_statement(
                    &tx,
                    "INSERT INTO roles VALUES (?, ?, ?)",
                    vec![role_id.into(), tenant_id.into(), slug.to_owned().into()],
                )
                .unwrap(),
            )
            .await
            .unwrap();
        }
        for (tenant_id, role_id) in [(tenant, role), (foreign, foreign_role)] {
            tx.execute_raw(
                role_statement(
                    &tx,
                    "INSERT INTO rbac_artifact_role_permissions VALUES (?, ?)",
                    vec![tenant_id.into(), role_id.into()],
                )
                .unwrap(),
            )
            .await
            .unwrap();
        }
        let user = Uuid::new_v4();
        tx.execute_raw(
            role_statement(
                &tx,
                "INSERT INTO users VALUES (?, ?)",
                vec![user.into(), tenant.into()],
            )
            .unwrap(),
        )
        .await
        .unwrap();
        tx.execute_raw(
            role_statement(
                &tx,
                "INSERT INTO user_roles VALUES (?, ?)",
                vec![user.into(), role.into()],
            )
            .unwrap(),
        )
        .await
        .unwrap();
        let (destinations, protects_target) =
            artifact_role_delegation_restrictions_on(&tx, tenant, None)
                .await
                .unwrap();
        assert_eq!(destinations, std::collections::HashSet::from([role]));
        assert!(!protects_target, "creation has no target membership");
        let (destinations, protects_target) =
            artifact_role_delegation_restrictions_on(&tx, tenant, Some(user))
                .await
                .unwrap();
        assert_eq!(destinations, std::collections::HashSet::from([role]));
        assert!(protects_target);
        let manage = [Permission::MODULES_MANAGE];
        let users = [Permission::USERS_MANAGE];
        for (principal, admitted, live) in [
            (None, &manage[..], &manage[..]),
            (
                Some(AuthPrincipalKind::DelegatedUser),
                &manage[..],
                &manage[..],
            ),
            (Some(AuthPrincipalKind::Service), &manage[..], &manage[..]),
            (Some(AuthPrincipalKind::DirectUser), &manage[..], &users[..]),
            (Some(AuthPrincipalKind::DirectUser), &users[..], &manage[..]),
        ] {
            assert!(matches!(
                ensure_role_artifact_delegation_on(
                    &tx, tenant, "editor", principal, admitted, live,
                )
                .await,
                Err(RbacRolePersistenceError::Policy(
                    RbacRoleMutationPolicyError::ArtifactRoleDelegationForbidden
                ))
            ));
        }
        ensure_role_artifact_delegation_on(
            &tx,
            tenant,
            "editor",
            Some(AuthPrincipalKind::DirectUser),
            &manage,
            &manage,
        )
        .await
        .unwrap();
        // A same-slug foreign role is not the local destination.
        ensure_role_artifact_delegation_on(&tx, tenant, "clean", None, &[], &[])
            .await
            .unwrap();
        assert!(matches!(
            ensure_role_artifact_delegation_on(&tx, tenant, "missing", None, &[], &[]).await,
            Err(RbacRolePersistenceError::RoleNotFound(_))
        ));
        // An invite cannot inherit a grant added since issuance.
        tx.execute_raw(
            role_statement(
                &tx,
                "INSERT INTO rbac_artifact_role_permissions VALUES (?, ?)",
                vec![tenant.into(), clean_role.into()],
            )
            .unwrap(),
        )
        .await
        .unwrap();
        assert!(matches!(
            ensure_role_artifact_delegation_on(&tx, tenant, "clean", None, &[], &[]).await,
            Err(RbacRolePersistenceError::Policy(
                RbacRoleMutationPolicyError::ArtifactRoleDelegationForbidden
            ))
        ));
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn persisted_role_mutations_preserve_tenant_and_active_admin_authority() {
        use sea_orm::{ConnectionTrait, Database, TransactionTrait};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("PRAGMA foreign_keys = ON")
            .await
            .unwrap();
        // These are the host-owned relation parents. UUID values use the same
        // native SeaORM codec as the live server models.
        for ddl in [
            "CREATE TABLE users (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, status TEXT NOT NULL, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP)",
            "CREATE TABLE roles (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, name TEXT NOT NULL, slug TEXT NOT NULL, description TEXT, is_system BOOLEAN NOT NULL, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, UNIQUE (tenant_id, slug))",
            "CREATE TABLE user_roles (id BLOB PRIMARY KEY, user_id BLOB NOT NULL REFERENCES users(id), role_id BLOB NOT NULL REFERENCES roles(id), UNIQUE (user_id, role_id))",
            "CREATE TABLE permissions (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, resource TEXT NOT NULL, action TEXT NOT NULL, description TEXT, UNIQUE (tenant_id, resource, action))",
            "CREATE TABLE role_permissions (id BLOB PRIMARY KEY, role_id BLOB NOT NULL REFERENCES roles(id), permission_id BLOB NOT NULL REFERENCES permissions(id), UNIQUE (role_id, permission_id))",
        ] {
            db.execute_unprepared(ddl).await.unwrap();
        }
        let tenant = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        let admin = Uuid::new_v4();
        let successor = Uuid::new_v4();
        let foreign_admin = Uuid::new_v4();
        for (id, tenant_id) in [
            (admin, tenant),
            (successor, tenant),
            (foreign_admin, other_tenant),
        ] {
            db.execute_raw(
                role_statement(
                    &db,
                    "INSERT INTO users (id, tenant_id, status) VALUES (?, ?, 'active')",
                    vec![id.into(), tenant_id.into()],
                )
                .unwrap(),
            )
            .await
            .unwrap();
        }
        let tx = db.begin().await.unwrap();
        for (id, tenant_id) in [(admin, tenant), (foreign_admin, other_tenant)] {
            crate::RbacRoleAssignmentDbWriter::assign_role_on(
                &tx,
                tenant_id,
                id,
                UserRole::SuperAdmin,
            )
            .await
            .unwrap();
        }
        tx.commit().await.unwrap();

        // A malformed historical relation must not give a foreign user the
        // local role label or canonical administrator membership.
        let tx = db.begin().await.unwrap();
        let local_role = lock_role_row_on(&tx, tenant, "super_admin")
            .await
            .unwrap()
            .unwrap();
        tx.execute_raw(
            role_statement(
                &tx,
                "INSERT INTO user_roles (id, user_id, role_id) VALUES (?, ?, ?)",
                vec![
                    Uuid::new_v4().into(),
                    foreign_admin.into(),
                    local_role.into(),
                ],
            )
            .unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(
            resolve_role_hierarchy_on(&tx, tenant, foreign_admin)
                .await
                .unwrap(),
            UserRole::Customer
        );
        assert_eq!(
            resolve_persisted_role_slug_on(&tx, tenant, foreign_admin)
                .await
                .unwrap(),
            "customer"
        );
        assert!(
            !holds_canonical_super_admin_on(&tx, tenant, foreign_admin)
                .await
                .unwrap()
        );
        tx.rollback().await.unwrap();

        let tx = db.begin().await.unwrap();
        assert_eq!(
            count_remaining_active_super_admins_on(&tx, tenant, admin)
                .await
                .unwrap(),
            0
        );
        assert!(
            is_last_active_super_admin_on(&tx, tenant, admin)
                .await
                .unwrap()
        );
        assert!(
            !is_last_active_super_admin_on(&tx, tenant, foreign_admin)
                .await
                .unwrap()
        );
        let request = RbacUserRoleMutationRequest {
            tenant_id: tenant,
            actor_id: admin,
            actor_tenant_id: tenant,
            actor_role: UserRole::SuperAdmin,
            target_user_id: admin,
            requested_role: UserRole::SuperAdmin,
            resulting_status: None,
        };
        assert_eq!(
            plan_persisted_user_role_mutation_on(&tx, request.clone())
                .await
                .unwrap(),
            RbacRoleMutationOutcome::Noop,
        );
        let mut demotion = request.clone();
        demotion.requested_role = UserRole::Customer;
        assert!(matches!(
            plan_persisted_user_role_mutation_on(&tx, demotion).await,
            Err(RbacRolePersistenceError::Policy(
                RbacRoleMutationPolicyError::LastActiveSuperAdmin
            ))
        ));
        let mut escalation = request.clone();
        escalation.actor_id = successor;
        escalation.actor_role = UserRole::Admin;
        assert!(matches!(
            plan_persisted_user_role_mutation_on(&tx, escalation).await,
            Err(RbacRolePersistenceError::Policy(
                RbacRoleMutationPolicyError::CannotAssignPeerOrHigherRole
            ))
        ));
        let mut mismatch = request;
        mismatch.actor_tenant_id = other_tenant;
        assert!(matches!(
            plan_persisted_user_role_mutation_on(&tx, mismatch).await,
            Err(RbacRolePersistenceError::Policy(
                RbacRoleMutationPolicyError::ActorTenantMismatch
            ))
        ));
        assert!(
            !replace_persisted_user_role_on(&tx, tenant, admin, UserRole::SuperAdmin)
                .await
                .unwrap()
        );
        assert!(matches!(
            replace_persisted_user_role_on(&tx, tenant, admin, UserRole::Customer).await,
            Err(RbacRolePersistenceError::Policy(
                RbacRoleMutationPolicyError::LastActiveSuperAdmin
            ))
        ));
        for change in [
            RbacUserAuthorityChange {
                status: Some(UserStatus::Inactive),
                ..Default::default()
            },
            RbacUserAuthorityChange {
                deleting: true,
                ..Default::default()
            },
        ] {
            assert!(matches!(
                ensure_user_authority_continuity_on(&tx, tenant, admin, &change).await,
                Err(RbacRolePersistenceError::Policy(
                    RbacRoleMutationPolicyError::LastActiveSuperAdmin
                ))
            ));
        }
        assert!(matches!(
            replace_persisted_user_role_on(&tx, other_tenant, admin, UserRole::Customer).await,
            Err(RbacRolePersistenceError::TargetNotFound)
        ));
        tx.rollback().await.unwrap();
        assert!(
            has_exact_tenant_role_assignment_on(&db, tenant, admin, &UserRole::SuperAdmin)
                .await
                .unwrap()
        );

        let tx = db.begin().await.unwrap();
        crate::RbacRoleAssignmentDbWriter::assign_role_on(
            &tx,
            tenant,
            successor,
            UserRole::SuperAdmin,
        )
        .await
        .unwrap();
        assert_eq!(
            count_remaining_active_super_admins_on(&tx, tenant, admin)
                .await
                .unwrap(),
            1
        );
        assert!(
            replace_persisted_user_role_on(&tx, tenant, admin, UserRole::Customer)
                .await
                .unwrap()
        );
        tx.commit().await.unwrap();
        assert!(
            has_exact_tenant_role_assignment_on(&db, tenant, admin, &UserRole::Customer)
                .await
                .unwrap()
        );

        let tx = db.begin().await.unwrap();
        crate::RbacRoleAssignmentDbWriter::assign_role_on(&tx, tenant, admin, UserRole::Manager)
            .await
            .unwrap();
        assert!(
            !has_exact_tenant_role_assignment_on(&tx, tenant, admin, &UserRole::Customer)
                .await
                .unwrap()
        );
        assert!(
            replace_persisted_user_role_on(&tx, tenant, admin, UserRole::Customer)
                .await
                .unwrap()
        );
        tx.commit().await.unwrap();
        assert!(
            has_exact_tenant_role_assignment_on(&db, tenant, admin, &UserRole::Customer)
                .await
                .unwrap()
        );

        let tx = db.begin().await.unwrap();
        db_status_update(&tx, successor, "inactive").await;
        // Removing an inactive administrator cannot reduce the active set.
        ensure_user_authority_continuity_on(
            &tx,
            tenant,
            successor,
            &RbacUserAuthorityChange {
                deleting: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        assert!(
            has_exact_tenant_role_assignment_on(
                &db,
                other_tenant,
                foreign_admin,
                &UserRole::SuperAdmin
            )
            .await
            .unwrap()
        );
    }

    async fn db_status_update(db: &sea_orm::DatabaseTransaction, user: Uuid, status: &str) {
        use sea_orm::ConnectionTrait;
        db.execute_raw(
            role_statement(
                db,
                "UPDATE users SET status = ? WHERE id = ?",
                vec![status.into(), user.into()],
            )
            .unwrap(),
        )
        .await
        .unwrap();
    }

    fn facts() -> RbacRoleMutationFacts {
        let tenant_id = Uuid::new_v4();
        RbacRoleMutationFacts {
            tenant_id,
            actor_id: Uuid::new_v4(),
            actor_tenant_id: tenant_id,
            actor_role: UserRole::Admin,
            target_user_id: Uuid::new_v4(),
            target_tenant_id: tenant_id,
            target_role: UserRole::Customer,
            target_status: UserStatus::Active,
            requested_role: UserRole::Manager,
            resulting_status: UserStatus::Active,
            assignment_is_exact: false,
            remaining_active_super_admins: 0,
        }
    }

    #[test]
    fn approved_replacement_builds_typed_event() {
        let plan = match plan_user_role_mutation(facts()).unwrap() {
            RbacRoleMutationOutcome::Apply(plan) => plan,
            RbacRoleMutationOutcome::Noop => panic!("replacement must apply"),
        };

        assert_eq!(plan.change(), RbacRoleMutationChange::RoleReplaced);
        assert_eq!(
            plan.integration_event(4).unwrap().event_type(),
            RBAC_EVENT_USER_ROLE_REPLACED
        );
    }

    #[test]
    fn exact_same_role_is_noop_but_malformed_same_role_is_repair() {
        let mut exact = facts();
        exact.target_role = UserRole::Manager;
        exact.assignment_is_exact = true;
        assert_eq!(
            plan_user_role_mutation(exact).unwrap(),
            RbacRoleMutationOutcome::Noop
        );

        let mut malformed = facts();
        malformed.target_role = UserRole::Manager;
        let plan = match plan_user_role_mutation(malformed).unwrap() {
            RbacRoleMutationOutcome::Apply(plan) => plan,
            RbacRoleMutationOutcome::Noop => panic!("malformed assignment must repair"),
        };
        assert_eq!(plan.change(), RbacRoleMutationChange::AssignmentRepaired);
        assert_eq!(
            plan.integration_event(5).unwrap().event_type(),
            RBAC_EVENT_USER_ROLE_ASSIGNMENT_REPAIRED
        );
    }

    #[test]
    fn exact_assignment_is_noop_even_when_grants_imply_a_higher_rank() {
        let mut exact = facts();
        exact.actor_role = UserRole::SuperAdmin;
        exact.target_role = UserRole::Admin;
        exact.requested_role = UserRole::Manager;
        exact.assignment_is_exact = true;
        assert_eq!(
            plan_user_role_mutation(exact.clone()).unwrap(),
            RbacRoleMutationOutcome::Noop,
        );

        // The exact membership does not bypass target-management authority.
        exact.actor_role = UserRole::Admin;
        assert_eq!(
            plan_user_role_mutation(exact).unwrap_err(),
            RbacRoleMutationPolicyError::CannotManagePeerOrHigherUser,
        );
    }

    #[test]
    fn hierarchy_and_tenant_scope_fail_closed() {
        assert!(require_request_role_grant(&UserRole::Admin, &[], &UserRole::Customer).is_ok());
        assert!(matches!(
            require_request_role_grant(
                &UserRole::Admin,
                &[rustok_api::Permission::USERS_MANAGE],
                &UserRole::Manager,
            ),
            Err(RbacRoleMutationPolicyError::RequestAuthorityCeiling { .. })
        ));
        let mut peer = facts();
        peer.requested_role = UserRole::Admin;
        assert_eq!(
            plan_user_role_mutation(peer).unwrap_err(),
            RbacRoleMutationPolicyError::CannotAssignPeerOrHigherRole
        );

        let mut foreign = facts();
        foreign.target_tenant_id = Uuid::new_v4();
        assert_eq!(
            plan_user_role_mutation(foreign).unwrap_err(),
            RbacRoleMutationPolicyError::TargetTenantMismatch
        );
    }

    #[test]
    fn last_active_super_admin_removal_is_rejected() {
        let tenant_id = Uuid::new_v4();
        let error = plan_user_role_mutation(RbacRoleMutationFacts {
            tenant_id,
            actor_id: Uuid::new_v4(),
            actor_tenant_id: tenant_id,
            actor_role: UserRole::SuperAdmin,
            target_user_id: Uuid::new_v4(),
            target_tenant_id: tenant_id,
            target_role: UserRole::SuperAdmin,
            target_status: UserStatus::Active,
            requested_role: UserRole::Admin,
            resulting_status: UserStatus::Active,
            assignment_is_exact: false,
            remaining_active_super_admins: 0,
        })
        .unwrap_err();

        assert_eq!(error, RbacRoleMutationPolicyError::LastActiveSuperAdmin);
    }

    #[test]
    fn inferred_super_admin_rank_is_not_break_glass_membership() {
        let mut request = facts();
        request.actor_id = request.target_user_id;
        request.actor_role = UserRole::SuperAdmin;
        request.target_role = UserRole::SuperAdmin;
        request.requested_role = UserRole::Customer;
        request.remaining_active_super_admins = 0;
        assert!(matches!(
            plan_user_role_mutation_with_membership(request.clone(), false).unwrap(),
            RbacRoleMutationOutcome::Apply(_)
        ));
        assert_eq!(
            plan_user_role_mutation_with_membership(request, true).unwrap_err(),
            RbacRoleMutationPolicyError::LastActiveSuperAdmin
        );
    }

    #[test]
    fn persisted_builtin_role_rank_survives_restricted_permission_edits() {
        let memberships = [(Uuid::new_v4(), "manager".to_string())];
        assert_eq!(
            most_privileged_persisted_role(&memberships, &[]),
            UserRole::Manager
        );
        assert_eq!(
            most_privileged_persisted_role(&memberships, &[rustok_api::Permission::USERS_MANAGE]),
            UserRole::Manager
        );
    }

    #[test]
    fn self_demotion_still_requires_assignable_target_role() {
        let mut self_demotion = facts();
        self_demotion.target_user_id = self_demotion.actor_id;
        self_demotion.target_role = UserRole::Admin;
        self_demotion.requested_role = UserRole::Manager;
        assert!(matches!(
            plan_user_role_mutation(self_demotion).unwrap(),
            RbacRoleMutationOutcome::Apply(_)
        ));
    }

    #[tokio::test]
    async fn custom_role_assignment_by_slug_enforces_ceiling_and_noop() {
        use sea_orm::{ConnectionTrait, Database, TransactionTrait};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for ddl in [
            "CREATE TABLE users (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, status TEXT NOT NULL, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP)",
            "CREATE TABLE roles (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, name TEXT NOT NULL, slug TEXT NOT NULL, description TEXT, is_system BOOLEAN NOT NULL, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, UNIQUE (tenant_id, slug))",
            "CREATE TABLE user_roles (id BLOB PRIMARY KEY, user_id BLOB NOT NULL REFERENCES users(id), role_id BLOB NOT NULL REFERENCES roles(id), UNIQUE (user_id, role_id))",
            "CREATE TABLE permissions (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, resource TEXT NOT NULL, action TEXT NOT NULL, description TEXT, UNIQUE (tenant_id, resource, action))",
            "CREATE TABLE role_permissions (id BLOB PRIMARY KEY, role_id BLOB NOT NULL REFERENCES roles(id), permission_id BLOB NOT NULL REFERENCES permissions(id), UNIQUE (role_id, permission_id))",
        ] {
            db.execute_unprepared(ddl).await.unwrap();
        }
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let target = Uuid::new_v4();
        for id in [actor, target] {
            db.execute_raw(
                role_statement(
                    &db,
                    "INSERT INTO users (id, tenant_id, status) VALUES (?, ?, 'active')",
                    vec![id.into(), tenant.into()],
                )
                .unwrap(),
            )
            .await
            .unwrap();
        }
        let role_id = Uuid::new_v4();
        let manager_role_id = Uuid::new_v4();
        db.execute_raw(
            role_statement(
                &db,
                "INSERT INTO roles (id, tenant_id, name, slug, is_system) VALUES (?, ?, 'Content Editor', 'content_editor', FALSE)",
                vec![role_id.into(), tenant.into()],
            )
            .unwrap(),
        )
        .await
        .unwrap();
        db.execute_raw(
            role_statement(
                &db,
                "INSERT INTO roles (id, tenant_id, name, slug, is_system) VALUES (?, ?, 'Manager', 'manager', TRUE)",
                vec![manager_role_id.into(), tenant.into()],
            )
            .unwrap(),
        )
        .await
        .unwrap();
        for permission in [
            rustok_api::Permission::POSTS_READ,
            rustok_api::Permission::POSTS_DELETE,
        ] {
            let permission_id = Uuid::new_v4();
            db.execute_raw(
                role_statement(
                    &db,
                    "INSERT INTO permissions (id, tenant_id, resource, action) VALUES (?, ?, ?, ?)",
                    vec![
                        permission_id.into(),
                        tenant.into(),
                        permission.resource.to_string().into(),
                        permission.action.to_string().into(),
                    ],
                )
                .unwrap(),
            )
            .await
            .unwrap();
            db.execute_raw(
                role_statement(
                    &db,
                    "INSERT INTO role_permissions (id, role_id, permission_id) VALUES (?, ?, ?)",
                    vec![Uuid::new_v4().into(), role_id.into(), permission_id.into()],
                )
                .unwrap(),
            )
            .await
            .unwrap();
            if permission == rustok_api::Permission::POSTS_DELETE {
                db.execute_raw(
                    role_statement(
                        &db,
                        "INSERT INTO role_permissions (id, role_id, permission_id) VALUES (?, ?, ?)",
                        vec![Uuid::new_v4().into(), manager_role_id.into(), permission_id.into()],
                    )
                    .unwrap(),
                )
                .await
                .unwrap();
            }
        }

        let request =
            |actor_permissions: Vec<rustok_api::Permission>| RbacCustomRoleAssignmentRequest {
                tenant_id: tenant,
                actor_id: actor,
                actor_tenant_id: tenant,
                actor_role: UserRole::Admin,
                actor_permissions,
                target_user_id: target,
                requested_role_slug: "content_editor".to_string(),
                resulting_status: None,
            };

        // Ceiling: the role grants posts:delete, which this actor lacks.
        let tx = db.begin().await.unwrap();
        let error = plan_persisted_custom_role_assignment_on(
            &tx,
            request(vec![rustok_api::Permission::POSTS_READ]),
        )
        .await
        .unwrap_err();
        assert!(matches!(
            error,
            RbacRolePersistenceError::Policy(
                RbacRoleMutationPolicyError::CustomRequestAuthorityCeiling { .. }
            )
        ));
        tx.rollback().await.unwrap();

        // Built-in slugs are refused on the custom path.
        let tx = db.begin().await.unwrap();
        let mut builtin_request = request(vec![rustok_api::Permission::POSTS_MANAGE]);
        builtin_request.requested_role_slug = "admin".to_string();
        let error = plan_persisted_custom_role_assignment_on(&tx, builtin_request)
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            RbacRolePersistenceError::Policy(
                RbacRoleMutationPolicyError::BuiltInRoleRequiresCanonicalPath(_)
            )
        ));
        tx.rollback().await.unwrap();

        assert_eq!(
            resolve_persisted_role_slug_on(&db, tenant, target)
                .await
                .unwrap(),
            "customer"
        );
        // Within the ceiling the assignment plans, applies, and then no-ops.
        let tx = db.begin().await.unwrap();
        let plan = plan_persisted_custom_role_assignment_on(
            &tx,
            request(vec![rustok_api::Permission::POSTS_MANAGE]),
        )
        .await
        .unwrap()
        .expect("custom role assignment should plan");
        assert_eq!(plan.role_slug(), "content_editor");
        assert_eq!(plan.integration_event(1).unwrap(), None);
        assert!(
            replace_persisted_user_role_by_slug_on(&tx, tenant, target, "content_editor")
                .await
                .unwrap()
        );
        assert!(
            !replace_persisted_user_role_by_slug_on(&tx, tenant, target, "content_editor")
                .await
                .unwrap()
        );
        assert!(
            plan_persisted_custom_role_assignment_on(
                &tx,
                request(vec![rustok_api::Permission::POSTS_MANAGE])
            )
            .await
            .unwrap()
            .is_none()
        );
        tx.commit().await.unwrap();
        assert_eq!(
            resolve_persisted_role_slug_on(&db, tenant, target)
                .await
                .unwrap(),
            "content_editor"
        );

        // A SQL trigger may suppress either side of the replacement while
        // returning success to the driver. Both writers must reject that
        // incomplete effect before the transaction owner publishes an event.
        for operation in ["INSERT", "DELETE"] {
            db.execute_unprepared(&format!(
                "CREATE TRIGGER suppress_membership BEFORE {operation} ON user_roles BEGIN SELECT RAISE(IGNORE); END;"
            )).await.unwrap();

            let tx = db.begin().await.unwrap();
            let expected = if operation == "INSERT" {
                "user role assignment"
            } else {
                "exact tenant role assignment"
            };
            assert!(matches!(
                replace_persisted_user_role_on(&tx, tenant, target, UserRole::Manager).await,
                Err(RbacRolePersistenceError::Assignment(
                    crate::RbacRoleAssignmentError::MissingPersistedRecord(record)
                )) if record == expected
            ));
            tx.rollback().await.unwrap();

            let tx = db.begin().await.unwrap();
            assert!(matches!(
                replace_persisted_user_role_by_slug_on(&tx, tenant, target, "manager").await,
                Err(RbacRolePersistenceError::Assignment(
                    crate::RbacRoleAssignmentError::MissingPersistedRecord(
                        "exact tenant role assignment"
                    )
                ))
            ));
            tx.rollback().await.unwrap();
            db.execute_unprepared("DROP TRIGGER suppress_membership")
                .await
                .unwrap();
            assert_eq!(
                load_tenant_role_memberships_on(&db, tenant, target)
                    .await
                    .unwrap(),
                vec![(role_id, "content_editor".to_string())],
            );
        }

        // Built-in slugs are tenant records too: an edited persisted Manager
        // role must not be assignable by an actor who lacks its added grant.
        let tx = db.begin().await.unwrap();
        let error = validate_persisted_role_grant_on(
            &tx,
            tenant,
            &[rustok_api::Permission::POSTS_READ],
            "manager",
        )
        .await
        .unwrap_err();
        assert!(matches!(
            error,
            RbacRolePersistenceError::Policy(
                RbacRoleMutationPolicyError::RequestAuthorityCeiling {
                    role: UserRole::Manager,
                    permission: rustok_api::Permission::POSTS_DELETE,
                }
            )
        ));
        tx.rollback().await.unwrap();

        // Permission edits must not demote the target's management rank: a
        // restricted Manager role still protects its holder from peer edits.
        db.execute_raw(
            role_statement(
                &db,
                "INSERT INTO user_roles (id, user_id, role_id) VALUES (?, ?, ?)",
                vec![Uuid::new_v4().into(), target.into(), manager_role_id.into()],
            )
            .unwrap(),
        )
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        let error = plan_persisted_user_role_mutation_on(
            &tx,
            RbacUserRoleMutationRequest {
                tenant_id: tenant,
                actor_id: actor,
                actor_tenant_id: tenant,
                actor_role: UserRole::Manager,
                target_user_id: target,
                requested_role: UserRole::Customer,
                resulting_status: None,
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(
            error,
            RbacRolePersistenceError::Policy(
                RbacRoleMutationPolicyError::CannotManagePeerOrHigherUser
            )
        ));
        tx.rollback().await.unwrap();
    }
}

#[cfg(test)]
mod effective_role_hierarchy_tests {
    use super::most_privileged_persisted_role;
    use crate::PermissionAvailability;
    use rustok_api::Permission;
    use rustok_core::UserRole;
    use std::collections::{BTreeMap, BTreeSet};
    use uuid::Uuid;

    #[test]
    fn dormant_module_grants_do_not_raise_custom_role_hierarchy() {
        let memberships = vec![(Uuid::new_v4(), "custom_operator".to_string())];
        let persisted = vec![
            Permission::USERS_UPDATE,
            Permission::PRODUCTS_READ,
            Permission::ORDERS_READ,
        ];
        let availability = PermissionAvailability::new(
            BTreeMap::from([("orders:read".to_string(), "commerce".to_string())]),
            BTreeSet::new(),
        );
        let effective = availability.active_permissions(&persisted);

        assert_eq!(
            most_privileged_persisted_role(&memberships, &persisted),
            UserRole::Manager,
        );
        assert_eq!(
            most_privileged_persisted_role(&memberships, &effective),
            UserRole::Customer,
        );
    }
}
