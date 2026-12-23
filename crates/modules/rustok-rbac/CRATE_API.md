# rustok-rbac / CRATE_API

## Public Modules
`bootstrap`, `catalog`, `consistency`, `dto`, `error`, `graphql`, `module`, `ports`, `presentation`, `services`.

## Platform Capability Bindings
- **Core Module Registration**: Exposes `RbacModule` implementing `RusToKModule` (slug `"rbac"`, kind `ModuleKind::Core`) and `MigrationSource`.
- **Runtime Extensions**: Registers `SharedTenantRbacCatalog` providing built-in role selection metadata and the canonical advertised static `Permission::CATALOG`; neither is live grant authority.
- **Permission Decision Port**:
  - `RbacPermissionDecisionPort` (`rbac.permission_decision`): Transport-neutral permission decision evaluator (`check_permissions`).
    Consumer imports live in [`rustok-rbac-ports`](ports/README.md);
    provider construction remains in `rustok-rbac`.
  - `RbacPermissionDecisionProvider` wrapping authoritative `PermissionResolver`.
- **Persisted user authority**: `DatabasePersistedUserAuthorityReader::shared`
  binds the owner reader for trusted background callers. It reads uncached
  grants for one exact active tenant and active user; identity, grants,
  and the optional role come from a single read snapshot. Inactive and
  missing identities are denied. Administrative relation inspection is
  unchanged. It is not a replacement for an
  authenticated principal or a transaction-bound write authorization.
- **Permission Resolution & Evaluation**:
  - `PermissionResolver`, `RuntimePermissionResolver`, `RelationPermissionStore`
  - `RelationPermissionStore::load_permissions_for_user` requires a coherent
    tenant/user graph read; the SeaORM adapter uses one SQL statement.
  - `RelationPermissionStore::cached_permissions_are_current` validates a
    candidate against current authority; the default compares a fresh typed read,
    and SeaORM checks exact persisted vocabulary pairs with a typed fallback.
    Every accepted fill and hit needs authority validation;
    `PermissionCache::is_lookup_current` rechecks the local generation after
    this asynchronous observation.
  - `PermissionCacheResolutionError<E>` distinguishes store failure from exhausted
    cache-generation validation. Cached resolution returns this typed error;
    runtime adapters must map it without creating an authorization decision.
  - `static_actor_authority_covers_on`: observe the original membership/role
    revision and effective coverage of an admitted human permission ceiling in
    one statement. Missing subject, changed revision or uncovered grants deny;
    observation errors propagate. No scope expansion or transaction fence.
  - `evaluate_all_permissions`, `evaluate_any_permission`, `evaluate_single_permission`
  - `authorize_all_permissions`, `authorize_any_permission`, `authorize_permission`
  - `check_all_permissions`, `check_any_permission`, `check_permission`
  - `has_effective_permission_in_set`, `missing_permissions`
- **Transaction-bound control-plane authority** (GraphQL feature):
  - `RbacLockedMutationAuthority::restrict_to` narrows live grants to admitted
    effective grants; a management alternative must remain in both sets.
- **Artifact continuity revalidation**:
  - `RbacArtifactPermissionCatalog::revalidate_permission_continuity_for_commit_on`
    rechecks the exact approved receipt on a caller-owned SQL-only commit tail
    after earlier authority fences; it locks the current durable generation
    without advancing it. It neither transfers grants nor proves actor authority.
- **Role & Invalidation Management**:
  - Standalone PostgreSQL replacements acquire the existing role union in UUID
    order after the user fence. Bootstrap fences the exact system role before
    vocabulary writes; late contention fails without waiting.
  - `RbacRoleAssignmentDbWriter`, `RbacRoleMutationPlan`, `replace_persisted_user_role_on`
  - `read_permission_invalidation_generation`, `reserve_permission_invalidation_generation`
  - `plan_system_role_repair`, `apply_system_role_repair_in_transaction`
  - `RbacGraphqlRoleWriter::role_permissions_committed` receives the committed
    grant-change generation; its default delegates to `invalidate_role_users`.
    Hosts remain responsible for cache integration and generation reconciliation.

## Domain Collaborations
- **Core Platform Contract**: Reuses canonical `Permission` vocabulary from `rustok-api` and `rustok-core`.
- **Database Migrations**: Applies migration history for RBAC relation tenant integrity, invalidation state, artifact permission catalogs, permanent complete release admission seals, and localized presentations.
- **Events** carries typed role and artifact permission facts where the host wires publication. RBAC owns the mutation and cache generation.

## Primary Public Types and Signatures
- `pub struct RbacModule`
- `pub trait RbacPermissionDecisionPort`
- `pub struct RbacPermissionDecisionProvider<R>`
- `pub struct RbacPermissionCheckRequest`
- `pub struct RbacPermissionCheckResponse`
- `pub struct BuiltinTenantRbacCatalog`

## Dependencies on Other RusToK Crates
- `rustok-api`
- `rustok-core`
- `rustok-events`

## Common AI Mistakes
- Confuses `Resource/Action/Permission` from core with local DTOs.
- Adds permission checks in the wrong layer (instead of application/service boundary).
- Circumvents the permission cache or invalidation generation when updating role assignments.

## Minimum Contract Set

### Input DTOs/Commands
- `RbacPermissionCheckRequest` (`permissions`, `mode`)
- `RbacUserRoleMutationRequest`
- `RbacRoleAssignmentCommand`
- All changes to public DTO fields are considered breaking changes and require synchronized updates to transport adapters in `apps/server`.

### Domain Invariants
- Super admin continuity invariant: Cannot revoke or delete the last active super admin for a tenant.
- Tenant isolation: All role queries and permission evaluations are strictly tenant-scoped.
- Permission invalidation: Role mutations must advance the permission invalidation generation before commit.

### Events / Outbox Side Effects
- Where composed, role assignment lifecycle events use the host event publisher.
  GraphQL role-grant replacements commit the durable invalidation generation but
  do not currently emit a transactional outbox event for the grant edit.

### Errors / Failure Codes
- `RbacError`, `RbacRoleMutationPolicyError`, `RbacSystemRoleRepairError`, `RbacPresentationStoreError` represent typed failure contracts.

### Static composed permission ownership
The owner exposes `PermissionAvailability::compose_static_ownership` to
validate the host's static declarations. Reserved resources retain their
canonical domain owner even when a consumer also declares the key or the
owner is disabled/absent. The established independent Pages/Docs/Page Builder
group shares the legacy Pages vocabulary without alphabetic owner selection.
Noncanonical or competing unreserved exact
declarations fail closed. Native and artifact permission keys have separate
contracts; neither may reassign the static vocabulary. The host supplies
declarations and enabled module policy, not role ownership rules.
