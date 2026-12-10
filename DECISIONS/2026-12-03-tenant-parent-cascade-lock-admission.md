# Tenant Parent Cascade and Cross-Owner Lock Admission

- Date: 2026-12-03
- Decision status: Accepted
- Implementation status: In progress
- Owners: `rustok-auth` (credential descendants); `rustok-rbac` (static and artifact grants); `rustok-modules` (platform composition and security epoch); tenant deletion orchestration remains unowned until a tenant delete command is introduced
- Extends: [Tenant admission fence for session credential issuance](./2026-11-28-auth-session-tenant-admission.md), [Registry Trigger & Durable Generation Authority](./2026-12-02-registry-trigger-durable-generation-authority.md), and [Durable RBAC static role grant revision](./2026-11-27-rbac-role-grant-revision.md)
- Supersedes: None
- Superseded by: None

## Context

Tenant deletion is the outermost parent cascade. Existing Auth and RBAC
PostgreSQL triggers protected selected user, OAuth-app, session, role and
permission deletes, but no owner had admitted the complete tenant child graph
before native tenant FK actions began. A tenant DELETE could therefore hold
the tenant tuple while later cascade triggers encountered a busy child owned by
another transaction. The nested NOWAIT fences were not a substitute for an
outer tenant admission boundary.

RBAC artifact grants are owner-managed rows with restrictive tenant-scoped
parent foreign keys, not cascading children. Role and tenant teardown
must not implicitly revoke them. Retained operation receipts still restrict
role and actor deletion; permanent witnesses are not cascade targets.

The module security command also crossed two established orders. Host
authorization locked tenant/user/session and RBAC role rows before the Modules
platform slug fence, while artifact-composition writers acquire composition
before role authority. This inverted the slug/composition-to-role edge and
could form a wait cycle with a concurrent module transition.

The platform registry release witness, Modules security epoch, and RBAC
permission invalidation generation are independent durable authorities. A
single counter or a single undifferentiated lock chain would erase their
different owners and replay semantics.

## Decision

### Tenant parent cascades

Each child owner admits its own tenant-scoped child graph in a PostgreSQL
`BEFORE DELETE ON tenants` trigger. The trigger reserves relation write modes
with NOWAIT, checks complete RLS visibility, and locks exact child rows in
stable identity order with NOWAIT. A conflict aborts the complete tenant
DELETE with SQLSTATE 55P03. Native FK actions remain the writers of parent
deletion; the admission triggers do not synthesize Auth child effects.

Auth order is:

1. OAuth applications;
2. users;
3. direct sessions and their refresh history;
4. invitations and consumption receipts;
5. email-change requests;
6. OAuth tokens, authorization codes and consents;
7. OAuth application translations.

The app-before-user prefix matches OAuth and delegated administration. User
and session admission precedes token/history/receipt children. The existing
user, app and session parent triggers remain as nested defensive fences.

RBAC order is:

1. users;
2. roles;
3. permissions;
4. user-role memberships;
5. role-permission grants;
6. live artifact-role grants.

The RBAC owner removes static memberships and role-permission rows only after
their complete parent/child set is locked. Their existing revision and deferred
permission-generation triggers remain authoritative. A live artifact-role
grant is not silently deleted or orphaned: role and tenant hard deletion fail
until the grant is explicitly revoked. Immutable artifact operation receipts,
operation witnesses and permanent identity witnesses are retained. The
reserved `super_admin` role continues to prohibit tenant hard deletion; this
is an explicit fail-closed lifecycle boundary, not an implicit role rewrite.

SQLite retains its serialized-writer model. Its RBAC owner trigger performs the
same owner-owned static relation teardown and rejects active artifact grants.

### Tenant-bound Modules security commands

A direct-session security command uses this phased order:

1. shared active-tenant admission and ordered delegated OAuth-app parents;
2. actor user and exact direct-session credential;
3. platform slug advisory fence and activation row;
4. current module policy and persisted RBAC role/grant authority;
5. exclusive Modules security epoch for quarantine/revoke;
6. operation receipt;
7. security state;
8. Outbox write.

The host authorizer has two explicit phases. `authorize_identity` may acquire
only the tenant/app/user/session prefix. The Modules owner then acquires the
platform slug and activation fence. Action authorization locks current module
policy and RBAC roles only after that composition fence. The trait requires
both phases; a host adapter cannot silently omit identity admission.

Current identity and RBAC authority are still checked before idempotency replay.
Exact replay does not advance the security epoch or reserve a new receipt.
Clear-quarantine retains the same slug/role/receipt/state order but does not
advance the security epoch.

## Sources of truth and ownership

- Registry release mutation remains platform slug -> activation -> release
  authority witness -> publication request (when present) -> release row ->
  dependent artifacts, governance receipts and Outbox.
- Modules quarantine/revoke uses the Modules security epoch only after
  tenant/credential identity, platform composition and current RBAC authority.
- RBAC static/artifact mutations acquire tenant, actor, role, grant and
  operation-receipt fences before the durable permission invalidation
  generation. The generation is flushed before the owner writes Outbox.
- Auth session/recovery revisions, RBAC membership/grant revisions, RBAC
  global permission generation, registry release revisions and the Modules
  security epoch are distinct witnesses. They must never share counters.

These are workflow-specific partial orders, not a claim that every transaction
in the repository has been proven deadlock-free.

The tenant row is the parent admission boundary. Auth owns credential
descendants; RBAC owns static relations, live artifact grants and permission
invalidation generation; Modules owns platform composition and the security
epoch. Registry release witnesses remain separate from the Modules epoch.
There is no owner command for tenant hard deletion in this decision.

## Invariants

### Allowed states

- Tenant deletion either admits all visible Auth/RBAC children without waiting
  or rolls back before FK cascade effects commit.
- A tenant cascade cannot lock or delete another tenant's child rows.
- Static RBAC relations are removed by the RBAC owner before parent cascades,
  so surviving revision owners and deferred generation triggers observe the
  actual relation mutation.
- Role or tenant deletion cannot leave a live artifact-role grant orphaned.
- RBAC artifact operation receipts/witnesses, Auth invite terminal digest
  witnesses and permanent identity witnesses are not deleted by tenant
  metadata cascades. Tenant-scoped Auth consumption rows remain ordinary
  cascade metadata; their permanent terminal witnesses are separate.
- Module security action authorization holds tenant/credential identity before
  the platform slug and holds RBAC role authority after the slug.
- Security epoch, operation receipt and security state are acquired in that
  order; Outbox remains the final transactional write.

### Forbidden states

- A tenant cascade waiting on an Auth or RBAC child while it owns the tenant
  row.
- A tenant cascade using a partial RLS-visible child set as complete authority.
- A role/tenant delete leaving a live artifact-role grant without its parent.
- A module security command acquiring RBAC role rows before the platform slug
  or acquiring tenant/user/session identity after the slug.
- A parent-cascade trigger waiting on an earlier-ranked owner row after
  the parent tuple is locked. Legacy role/permission parent triggers may probe
  cross-owner parents only with NOWAIT; they are fail-fast cascade admission,
  not waiting edges in the ordinary writer order.
- Treating registry revisions, Modules security epoch, RBAC revisions or RBAC
  invalidation generation as interchangeable.

## Data, transaction, and concurrency boundary

PostgreSQL parent admission and the subsequent foreign-key cascade share the
tenant deletion transaction. Admission takes owner-scoped relation modes
and exact child rows without waiting; it neither commits independently nor
provides a separate write path for Auth descendants. SQLite uses its existing
serialized-writer boundary. Module security commands hold the phased identity,
composition and authority locks through their receipt and state writes.

## Context dimensions

Child admission is scoped to the tenant being deleted. A module command
additionally binds the current actor, delegated OAuth parents when applicable,
the exact direct session, the platform slug and the action's current role/grant
authority. A platform-wide fence is not a substitute for tenant or credential
identity.

## Events and projections

Auth/RBAC cascade admission is database safety, not a new domain event.
There is currently no tenant deletion command that owns event publication.
This ADR does not claim event-coupled tenant deletion or expose a new hard-delete
API. Any future tenant deletion command must orchestrate the owner fences,
flush RBAC deferred generation before its Outbox write, and publish the
tenant lifecycle event in the same transaction. Direct SQL maintenance remains
outside that event contract.

## Failure semantics

Relation/row contention or incomplete visibility fails closed and rolls back
the complete owner transaction. Active artifact grants and the reserved
`super_admin` role reject hard deletion with a constraint error. Individual
lock retries are forbidden; retry, where explicitly supported, belongs at the
whole owner transaction boundary after successful rollback. No external effect
is replayed inside the transaction.

## Migration and cutover

- Auth migration: `m20261203_000005_fence_auth_tenant_parent_cascade`.
- RBAC migration: `m20261203_000006_fence_rbac_tenant_parent_cascades`.
- PostgreSQL installations with the original function use the forward maintenance
  migration `m20261210_000002_refresh_rbac_parent_cascade_function` to replace it
  with the canonical artifact-permission-ID ordering without recreating triggers
  or touching rows. SQLite is unchanged.
- Modules security authorization is split into identity admission before the
  platform slug and RBAC authority after it.

## Non-goals

- This ADR does not make privileged DDL, disabled triggers, superuser writes,
  or database restore safe.
- It does not introduce a tenant hard-delete API or event contract.
- It does not merge the registry witness, Modules security epoch, Auth
  credential revisions or RBAC invalidation generation.
- It does not claim global deadlock freedom for unlisted owners or workflows.

## Alternatives considered

- Let cascades wait on child locks. A transaction that already holds a
  conflicting child lock can wait on a parent or owner fence, so admission
  rejects contention before entering the cascade.
- Authenticate the actor only after the Modules composition lock. The accepted
  order acquires tenant and credential admission before composition and checks
  current RBAC authority after composition.

## Verification

- Source regressions cover busy Auth/RBAC tenant descendants and relation
  modes, unrelated-tenant isolation, artifact-grant and reserved-role rejection,
  immutable receipt retention, static permission-generation advancement,
  SQLite teardown, and the Modules authorization/slug phase order.
  PostgreSQL/SQLite execution, scoped compilation, migration smoke, and
  cross-process contention evidence remain pending. No production-readiness
  promotion is implied.

## Consequences

Busy descendants make a tenant deletion fail promptly. Maintenance callers
must retry the whole transaction when lock contention clears. Operators must
explicitly revoke live artifact grants before parent deletion.

A contested or incompletely visible child graph makes tenant deletion fail
fast, with no partial cascade. Module security commands follow the explicit
composition-before-RBAC phase order. These guarantees cover the named owner
paths only, not arbitrary cross-owner transactions or an unimplemented tenant
deletion API.
