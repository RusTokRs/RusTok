//! # RusToK RBAC Module
//!
//! Role-based access control (RBAC) helpers, permission evaluation, and catalog management.
//!
//! Provides permission resolution, policy enforcement, role mutation, system role repair,
//! localized permission presentations, and transport-neutral permission decision ports.

mod artifact_permission_assignment;
mod artifact_permission_catalog;
/// Static permission wire names are bounded before parsing or logging.
pub const MAX_STATIC_PERMISSION_NAME_BYTES: usize = 128;
/// Role patches may contain the complete platform vocabulary plus aliases.
pub const MAX_ROLE_PERMISSION_INPUTS: usize = 2048;

pub mod bootstrap;
pub mod catalog;
pub mod consistency;
mod control_plane;
pub mod dto;
pub mod error;
#[cfg(feature = "graphql")]
pub mod graphql;
mod invalidation_generation;
pub(crate) mod m20260714_900001_enforce_rbac_relation_tenant_integrity;
pub(crate) mod m20260714_900002_create_rbac_invalidation_state;
pub(crate) mod m20260716_000001_artifact_permission_catalog;
pub(crate) mod m20260717_000001_artifact_role_permissions;
pub(crate) mod m20260803_000001_canonicalize_artifact_permissions;
pub(crate) mod m20260914_000001_localized_presentations;
pub(crate) mod m20261127_000001_create_rbac_membership_revision;
pub(crate) mod m20261127_000003_create_rbac_role_grant_revision;
mod m20261127_000006_fence_rbac_relation_parents;
mod m20261127_000012_fence_rbac_invalidation_generation;
mod m20261127_000013_preserve_rbac_identity_witnesses;
mod m20261127_000016_fence_artifact_catalog_parents;
mod m20261127_000017_couple_artifact_grant_generation;
mod m20261127_000206_preserve_artifact_operation_witnesses;
mod m20261127_000207_couple_static_relation_generation;
mod m20261127_000208_fence_static_relation_rowids;
mod m20261128_000004_fence_rbac_static_parent_cascades;
mod m20261201_000216_fence_static_revision_write_modes;
mod m20261201_000222_seal_artifact_release_vocabulary;
mod m20261201_000233_verify_relation_generation_successor;
mod m20261201_000241_verify_static_relation_revision_successors;
mod m20261201_000242_verify_role_identity_revision_successor;
mod m20261201_000243_guard_static_parent_identity;
mod m20261203_000006_fence_rbac_tenant_parent_cascades;
mod m20261210_000002_refresh_rbac_parent_cascade_function;
mod m20261211_000001_create_role_assignment_history;
mod m20261212_000003_seed_digital_key_secret_grant;
mod m20261214_900001_create_rbac_native_role_permissions;
mod m20261214_900002_create_rbac_native_grant_operations;
mod m20261223_900001_preserve_native_grant_receipts;
mod membership_revision;
mod native_permission_read;
pub use native_permission_read::native_role_permission_granted_on;
pub mod module;
pub mod ports;
pub mod presentation;
mod repair;
mod role_assignment_history;
pub use role_assignment_history::RoleAssignmentHistoryCapture;
#[cfg(feature = "graphql")]
pub use role_assignment_history::{
    HistoricalRole, RoleAssignmentHistoryEntry, RoleAssignmentHistoryFilters,
    RoleAssignmentHistoryPage, RoleAssignmentHistoryReadError, read_role_assignment_history_on,
};
mod role_grant_revision;
mod role_mutation;
pub mod services;

pub use membership_revision::read_user_membership_revision_on;
pub use module::RbacModule;
pub use role_grant_revision::{
    InviteRoleGrantBinding, StaticActorAuthorityRevision, lock_actor_role_grants_on,
    lock_invite_role_grant_binding_on, lock_role_definition_authority_on,
    lock_user_admin_role_grants_on, read_static_actor_authority_revision_on,
};

pub use artifact_permission_assignment::{
    ArtifactPermissionAssignmentError, ArtifactPermissionAssignmentScope,
    ArtifactPermissionEventPublisher, ArtifactRolePermissionAssignmentCommand,
    ArtifactRolePermissionAssignmentResult, RbacArtifactPermissionAssignmentService,
    SeaOrmArtifactPermissionAuthorizer,
};
pub use artifact_permission_catalog::RbacArtifactPermissionCatalog;
pub use bootstrap::{RbacRoleAssignmentDbWriter, RbacRoleAssignmentError};
pub use catalog::BuiltinTenantRbacCatalog;
pub use consistency::{RbacConsistencyStats, load_consistency_stats};
pub use control_plane::has_role_assignment_history_permission;
pub use control_plane::{
    RbacControlPlaneAdmissionError, RbacControlPlanePrincipal, RbacWriteCapabilities,
    TenantPermissionCatalogRecord, TenantRoleOverviewRecord, has_control_plane_read_permission,
    load_tenant_permission_catalog_on, load_tenant_roles_overview_on,
    require_direct_control_plane_user,
};
pub use error::RbacError;
pub use invalidation_generation::{
    RBAC_PERMISSION_INVALIDATION_SCOPE, RbacInvalidationGenerationError,
    flush_static_relation_invalidation_generation, read_permission_invalidation_generation,
    reserve_permission_invalidation_generation,
};
pub use ports::{
    DatabasePersistedUserAuthorityReader, RbacPermissionCheckMode, RbacPermissionCheckRequest,
    RbacPermissionCheckResponse, RbacPermissionDecisionPort, RbacPermissionDecisionProvider,
};
pub use presentation::{
    RbacLocalizedPresentation, RbacPresentationResourceKind, RbacPresentationStore,
    RbacPresentationStoreError, SeaOrmRbacPresentationStore,
};

pub use repair::{
    RbacAffectedUser, RbacSystemRoleRepairError, RbacSystemRoleRepairOptions,
    RbacSystemRoleRepairReport,
};
pub use role_mutation::{
    MAX_ROLE_PROJECTION_USERS, RbacCustomRoleAssignmentPlan, RbacCustomRoleAssignmentRequest,
    RbacRoleMutationChange, RbacRoleMutationFacts, RbacRoleMutationOutcome, RbacRoleMutationPlan,
    RbacRoleMutationPolicyError, RbacRolePersistenceError, RbacUserAuthorityChange,
    RbacUserRoleMutationRequest, artifact_role_delegation_restrictions_on,
    count_remaining_active_super_admins_on, ensure_role_artifact_delegation_on,
    ensure_user_artifact_management_on, ensure_user_authority_continuity_on,
    has_artifact_administration_authority, has_exact_tenant_role_assignment_on,
    is_last_active_super_admin_on, plan_persisted_custom_role_assignment_on,
    plan_persisted_user_role_mutation_on, plan_user_role_mutation,
    replace_persisted_user_role_by_slug_on, replace_persisted_user_role_on,
    require_persisted_role_grants, require_request_role_grant, require_role_assignment,
    require_user_management, resolve_persisted_role_slug_on, resolve_persisted_role_slugs_on,
    resolve_role_hierarchy_on, resolve_role_hierarchy_with_permissions_on,
    validate_custom_role_grant_on, validate_persisted_role_grant_on,
};
pub use services::authz_mode::AuthzEngine;
pub use services::module_availability::{
    ModulePermissionStatus, PermissionAvailability, PermissionOwnershipError,
};
pub use services::permission_authorizer::{
    AuthorizationDecision, authorize_all_permissions, authorize_any_permission,
    authorize_permission,
};
pub use services::permission_evaluator::{
    PermissionEvaluation, evaluate_all_permissions, evaluate_any_permission,
    evaluate_single_permission,
};

pub use services::permission_policy::{
    DeniedReasonKind, PermissionCheckOutcome, check_all_permissions, check_any_permission,
    check_permission, denied_reason_for_denial, has_effective_permission_in_set,
    missing_permissions,
};

pub use services::permission_resolver::{PermissionResolution, PermissionResolver};
pub use services::relation_permission_resolver::{
    PermissionCache, PermissionCacheLookup, PermissionCacheResolutionError,
    RelationPermissionStore, SeaOrmRelationPermissionStore, authorize_current_permission,
    has_system_role_membership_on, invalidate_cached_permissions, load_role_user_ids_on,
    resolve_permissions_from_relations, resolve_permissions_with_cache,
    resolve_persisted_permissions_on, static_actor_authority_covers_on, tenant_role_user_ids_query,
};
pub use services::runtime_permission_resolver::RuntimePermissionResolver;

pub async fn plan_system_role_repair(
    db: &sea_orm::DatabaseConnection,
    tenant_id: Option<uuid::Uuid>,
) -> Result<RbacSystemRoleRepairReport, RbacSystemRoleRepairError> {
    repair::repair_system_roles(
        db,
        RbacSystemRoleRepairOptions {
            tenant_id,
            apply: false,
        },
    )
    .await
}

pub async fn apply_system_role_repair_in_transaction(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Option<uuid::Uuid>,
) -> Result<RbacSystemRoleRepairReport, RbacSystemRoleRepairError> {
    repair::repair_system_roles_in_transaction(
        db,
        RbacSystemRoleRepairOptions {
            tenant_id,
            apply: true,
        },
    )
    .await
}

#[cfg(test)]
mod contract_tests;
