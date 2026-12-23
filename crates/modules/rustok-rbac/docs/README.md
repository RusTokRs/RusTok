# `rustok-rbac` Documentation

`rustok-rbac` is the canonical RBAC runtime module in RusToK. Local
documentation for this module must live inside the crate, not spread across
`docs/architecture/*` or server-only notes.

## Purpose

- publish a unified RBAC runtime contract for permission resolution and checking;
- keep permission policy/evaluator and integration event contracts inside the module;
- keep `apps/server` in the adapter/wiring layer role, not as a second RBAC runtime.

## Scope

- relation-based source of truth: `roles`, `permissions`, `user_roles`, `role_permissions`;
- `PermissionResolver`, `RuntimePermissionResolver`, policy/evaluator and tenant policy authorization flow;
- cross-module event contracts for role assignment changes;
- permission-aware runtime contracts and typed RBAC primitives in conjunction with `rustok-core`;
- absence of rollout-mode and shadow-runtime logic in the live surface.

## Read-only role overview

GraphQL and native admin delegate to `load_tenant_roles_overview_on`. One
statement reads roles, tenant-matching grants and localized display names;
roles with no grants remain visible and empty tenants return an empty list.
Both transports resolve permission ownership and the routed tenant's module
policy through the same uncached host adapter. A policy lookup failure is a read error,
not evidence that any module is enabled or disabled. A standalone GraphQL host
without module composition can still omit that adapter. Composed ownership
includes reserved typed resource ownership for built-in modules, even if
another module consumes and declares the same permission. Brand, Pricing,
Bundles and Relations cannot become the owner of Product grants; marketplace
consumers cannot become the owner of Order grants. This holds when the
true owner is absent or disabled as well as when it is present. The existing
independent Pages, Docs and Page Builder hosts intentionally share the
legacy Pages vocabulary; only these known peers can activate it, and module
route admission remains separate. Unreserved
generic declarations have one exact-key owner; conflicting claims fail
closed, not by iteration order. Native third-party permissions remain in
their separate declared namespace. This is a read-only projection, never
an inferred grant, and preserves the persisted vocabulary. Content's orchestration references
cannot substitute for Blog or Forum domain availability.
Listing does not seed or repair authority. Bootstrap and explicit operator
repair retain their separate write boundaries. Both transports use system-first,
slug-ordered results. Static role grants are decoded through the same typed
permission reader as runtime authorization before comparison or presentation.
Accepted noncanonical spellings do not create extra catalog entries or hide
module dormancy; grant replacements can retain an existing dormant alias.
Malformed static rows return an error, not a misleading successful projection.
Role delegation and system-role consistency diagnostics use this same persisted
column decoder. A malformed resource/action pair cannot be repaired by joining
its columns into a valid wire permission; delegation rejects it and diagnostics
count it as invalid. Valid multi-segment resources and action aliases remain
supported. The focused SQLite regression is authored; execution is pending.
The static catalog prefers canonical-row metadata on alias collisions and
includes the built-in `messages:manage` grant. The advertised base comes from
`rustok_api::Permission::CATALOG`; the generic tenant catalog consumes the same
vocabulary, independent of default-role grants. This does not change parsing,
bootstrap grants, the authority ceiling, or the typed tenant overlay.

The Digital Keys access upgrade adds `digital_key_secrets:manage` to the
protected built-in Super Admin role. It preserves existing grants and leaves
all other roles to the normal delegation workflow. The RBAC migration is
transactional and runs during maintenance.
Regression sources are authored; execution is pending.

## Optimistic grant editing

The role overview returns an opaque `grantSnapshot` containing the persisted
role identity and static grant revision, observed in the same statement as the
grants. Next Admin and both Leptos transports send that original value as
`expectedGrantSnapshot` whenever an editor changes the grant set. The owner
compares it after locking the exact role in the transaction, before changing
metadata or grants, and returns a conflict on mismatch without retrying the
editor's intent. Successful mutations return the resulting snapshot. Metadata
only edits omit both fields. Direct callers must also supply
`expectedGrantSnapshot` for every non-null `permissions` replacement,
including an empty list. A missing, null, malformed or orphaned snapshot
does not authorize a write. Live owner authority and transaction rules
continue to apply.

## Role update identity

`updateRole` requires `roleId` and `slug` even for name and description
edits. The owner verifies the selection in the routed tenant and uses that
same identity through live authority re-admission, locking, and retries.
Both admin implementations compare metadata to the opened role. They omit
unchanged names and descriptions, including on grant-only edits; explicitly
clearing a description is encoded as null. The two Leptos paths use the same
GraphQL patch encoder.
A replacement role cannot receive the earlier draft. An update containing
`permissions` still also requires `expectedGrantSnapshot`. Admin clients
apply the update receipt only to the same UUID in their local lists.

## Optimistic role metadata editing

`roles`, `createRole`, and `updateRole` return `metadataSnapshot`, an
opaque witness to the persisted role UUID, name, and description. Both
editors retain it when opening the form and send `expectedMetadataSnapshot`
only with name or description edits (including explicit description clearing).
The owner compares the witness while holding the same tenant role lock used
for the update. A stale witness rejects the entire mutation before changing
metadata or permissions. Editing both fields still uses a single metadata
snapshot: reload and reconcile even if the other editor changed a different
metadata field. For built-in roles the witness also binds the routed locale
and the exact copy revision, or the English source revision when the locale
copy is absent. A newly added translation also invalidates the open draft.
The transaction carries that same observed revision into the copy write;
it never silently adopts a newer revision. Grant-only changes remain
independently guarded.

## Role deletion confirmation

`deleteRole` requires the confirmed role's `roleId`, `slug`,
`expectedGrantSnapshot`, and `expectedMetadataSnapshot`. Both admin clients
capture these from the role shown when the confirmation opens. The owner
rechecks the exact tenant/UUID/slug and both snapshots under the role lock
before any cleanup. A changed role requires a new confirmation. The owner
does not auto-refresh a retry, substitute a role at the same slug, or relax
the existing protection for the super administrator and assigned roles.
The grant snapshot covers the role's static permission set; it is not an
artifact-permission snapshot. Under the same role lock, deletion rejects
active artifact grants and retained artifact operation history. It neither
revokes grants nor removes idempotency receipts. Revocation is a separate
artifact administration action and keeps its history. The deletion receipt
is returned only after commit and both clients match its identity before
removing the role locally.

## Primary role projection

Admin user reads use the same RBAC projection in GraphQL and native Leptos.
It preserves the exact persisted slug: highest built-in rank first, then the
lexicographically first custom role when no built-in role is assigned. Existing
users without a tenant role display `customer`; that fallback grants no
permissions. The batch operation accepts up to 100 user IDs and excludes absent
and foreign-tenant users. A list page resolves the display roles in one query
after paging. Role filters still match any exact tenant membership, not only
the display role.

## Role assignment identity

`assignableUserRoles(userId:)` returns advisory choices for a selected user
from the user administration owner. A missing or foreign target, self-target,
or target outside the actor's hierarchy has no choices. The read checks the
request and current grant ceilings, current role definitions, last active
SuperAdmin continuity and artifact delegation. It does not seed, assign or lock
roles. Both admin clients clear choices on target or scope changes and require
an exact returned UUID and slug before submitting. The mutation still takes the
usual locks and independently rechecks the current policy before commit.

`assignUserRole` requires `userId`, `roleId` and `roleSlug` for built-in
and custom roles. There is no slug-only or enum-only assignment through
this operation. The host checks the UUID of the role in the ordered,
transaction-locked role set against the caller's selection, before planning
or applying membership changes. A missing or replaced selection is
rejected; an explicitly bound built-in role is never bootstrapped as a
substitute. The acknowledgement includes the user, role UUID and slug.
The existing user-administration commands that do not supply a selected
role identity retain their separate policy and bootstrap behavior.

Next Admin and Leptos both use the existing owner command. Leptos checks the
selected transport's session and tenant from the overview and confirms the
same user and role UUID/slug before reporting success. A lost response is not
retried on another transport.

## RBAC navigation admission

GraphQL `rbacReadAllowed` is a read-only hint derived from the same direct-principal,
tenant and permission gate as the role/catalog resolvers. It is not a grant or
an authorization substitute. Next.js observes this hint through the browser BFF;
Leptos filters its RBAC link using the typed effective permission snapshot, not
role labels. The actual owner reads independently enforce admission. Next.js loads the dashboard module policy through the BFF without the removed Auth.js bearer projection; the RBAC overview and mutations carry an explicit expected session identity. The BFF rejects mismatched lineage before forwarding the operation. Other shell routes retain their own policies; composed-host verification remains pending.

### Mutation controls

`rbacWriteCapabilities` exposes separate direct-tenant-principal hints:
`manageRoleDefinitions` for create/edit/delete and `assignUserRoles` for
membership assignment. Settings administrators without `users:manage` can
manage definitions but cannot assign users. Both clients use the owner's
permission predicates, and current transaction authority still governs
every mutation.

The Next Admin Users table and profile use the same assignment dialog and
session-scoped owner hint. The table reloads its results after the owner
acknowledges the assignment; a profile name change never submits a role
assignment as part of the same save action.

Leptos role create/edit/delete and assignment keep the overview session and
tenant bound to the draft. Native checks the routed tenant UUID and authenticated
session before dispatch; standalone GraphQL checks the routed tenant and bearer
session before sending. The fallback overview remains read-only. These checks
do not replace live owner authorization or the grant/metadata snapshots.

## Administrative read parity

Module availability is evaluated on the complete authority implied by each
grant. An undeclared action inherits the exact resource's module ownership;
a `manage` grant cannot remain active if a declared action on that resource
belongs to a disabled module. Mixed-owner wildcards are conservatively
dormant rather than projected into newly synthesized grants. Explicit enabled
concrete grants survive. Catalog annotation, role dormancy and mutation guards
share this owner decision with runtime snapshot filtering. Nested resources
remain separate; no grant rows or generation are changed. Regression sources
cover the Messenger missing-manage declaration and mixed-owner wildcard;
host integration tests are pending.

GraphQL and native Leptos share the owner catalog reader and read permission gate.
The native adapter uses the Modules definition catalog and requires the composed
policy reader, preserving all stored role grants and marking inactive keys.
Next.js selection keeps existing dormant grants when adding all available grants,
and both Next.js and Leptos edit forms seed from the union of active and inactive
persisted grants; dormant grants are removed only when explicitly unchecked.
Role overview, search and permission previews also show dormant grants as still
assigned. The UI shows exact stored SuperAdmin grants and omits unchanged grant
replacements on metadata-only edits. Native writes and Next.js navigation
permission parity remain separate gates. Source regressions authored, unrun.

## Transaction-bound management alternatives

GraphQL role update and deletion revalidate the requested tenant, role UUID
and slug in the locked row query. A rename between the initial locator read
and transaction admission returns not-found instead of applying stale slug
policy (including break-glass protection) to the renamed role. The regression
exercises both mutations; runtime verification is pending.

The host RBAC control-plane authority returns only the effective intersection
of the admitted request and current module-filtered grants. The GraphQL owner
also applies its request ceiling before testing management alternatives.
A disjoint old/new management permission pair never authorizes a mutation;
a concrete grant can survive a manage wildcard in either direction, but
cannot be widened to manage. Credential deadline and database fences remain
mandatory; source regressions are unrun.

Structured artifact namespace purge also consumes this host mutation authority:
credential/module/role fences are acquired on the Modules owner transaction
before receipt lookup and activation locks. Exact terminal replay requires
current admitted authority, and each commit checks the credential deadline.
Operational drain, legal holds and global lock-order execution evidence are
separate gates.

## Exact role-replacement effects

Built-in and slug-based replacement verify that the persisted tenant membership
set contains exactly the requested role before reporting success. A suppressed
insert or delete cannot be acknowledged as a successful replacement or reach
the corresponding host event and invalidation generation publication. Built-in
changes use the sealed v1 RBAC role event; custom-role changes use the generic
transactional UserUpdated event plus the durable generation and are never
coerced into the built-in-only event family. The existing transaction owner
must roll back on error; no additional identity locks or generation writes are
introduced. SQLite regression sources exercise ignored inserts and deletes with
rollback for both writers. Execution is pending.

Initial built-in assignment also verifies the requested membership exists
(conflict-do-nothing remains idempotent). Bootstrap reconciliation verifies
the entire persisted grant ID set, including stale-link removal. Missing-role
repair checks the exact tenant-owned canonical grant vocabulary before returning
its report; existing tenant-owned role definitions are not reconciled.
The caller-owned write transaction must roll back on a failed postcondition.
SQLite regression sources cover suppressed inserts/deletes, rollback and
idempotent retries; execution is pending.

System-role repair dry runs estimate missing rows; apply reports count only
actual permission and grant-link DML effects, not a prior missing-key read.
A competing vocabulary insert can win the unique key: repair reuses the
persisted winner without claiming its creation. Exact grant-set validation
still rejects incomplete effects before commit. No new generation write is
introduced; the existing static-relation generation triggers and host
recovery protocol remain authoritative. The SQLite conflict simulation is
authored; real PostgreSQL contention and compilation remain unverified.

### Repair generation and notification

The server and CLI repair adapters flush the static relation generation at
the SQL-only transaction tail when actual grant links changed, regardless of
the affected-user report. No additional generation is reserved. The server
clears its local permission cache and current request scope before publishing
the committed namespace watermark. On ambiguous commit failure it clears
local authority but does not publish an unconfirmed generation; remote
recovery remains the watchdog's responsibility. The CLI has no fan-out handle
and reports a generation only for actual static relation effects.
The older live CLI drift-removal packet predates the seed-only repair policy;
its historical retained evidence is not current-revision validation. Source
regressions for unused-role seeding and no-op repair are authored, unrun.

### Unconfirmed authorization commits

Standalone role replacement and Auth user-administration update/deactivation
expire the target's local RBAC authority on a failed commit acknowledgement
when the transaction changed authorization. GraphQL grant replacement invokes
a separate local-only host hook; the server clears the namespace cache and
request scope without a membership lookup. An unconfirmed generation is never
published or acknowledged. The original error still reaches the caller;
standalone replacement hides retryable driver conflicts at the commit boundary.
Transactional event publication remains before commit and the durable watchdog
recovers remote caches if the transaction actually committed. This is not a
proof of rollback or immediate cross-process revocation. Regression sources
cover the local settlement fence and GraphQL host hook, not a real lost
PostgreSQL commit acknowledgement. Execution is pending.

### Administrative scalar update replays

Auth user administration compares normalized email and optional display name
against the locked user row, and prepared shared metadata against persisted
metadata. An exact scalar replay does not update the row or emit UserUpdated
unless another actual role/status/password/Flex effect requires it. Explicit
blank-name clearing is distinct from omission. Live authorization and
settlement checks remain mandatory. Password replacements and localized Flex
writes retain their existing semantics; this is not a request-id receipt.
Account deactivation cannot use Inactive status alone as a completion witness:
credential cleanup, profile redaction and downstream deletion invalidation
may still be required. Durable deactivation receipts remain separate work.
Source regression with an event-transport spy is authored, unrun.

### Account deactivation effect validation

Before recording a successful account-deletion event, the existing owner
transaction must complete the status/recovery-revision transition, profile
redaction and credential cleanup. The lifecycle status writer rereads the
persisted successor; bulk session revocation (respecting the exact exception),
delegated OAuth token/code revocation and email-change cleanup reject any
remaining matching credential. Profile redaction verifies the persisted
hidden state, preserving its write fence. These checks run before the existing
generation/Outbox tail; they introduce no new lock namespace or generation
writes. The caller-owned transaction must roll back on a failed postcondition.
Inactive/hidden state alone does not prove downstream invalidation was recorded;
this is not a durable operation receipt, and delete_user still publishes the
deletion event on replay. Suppressed-write regression sources for status,
session, OAuth and profile effects are authored, unrun. Cross-owner profile
concurrency, email cleanup fault-injection and durable receipt semantics require
separate evidence.

## Standalone role lock ordering

PostgreSQL standalone replacement takes the target user fence, then the
existing target membership, destination and SuperAdmin continuity roles in
canonical UUID order before per-role checks. Bootstrap assignment fences
the user and exact system role before touching shared permission vocabulary;
a late role conflict fails via NOWAIT. Lazy missing-role creation and bulk
repair remain outside a complete cross-owner ordering proof. PostgreSQL
regression evidence is authored but unrun.

The host's committed replacement path retires the user's delegated OAuth tokens
and unused authorization codes on the same transaction, before generation
settlement, without revoking direct sessions. An exact same-role replay leaves
credentials unchanged. PostgreSQL uses Read Committed so the revoker sees an
OAuth issuance that finished before releasing the target user lock.

## Integration

- `SeaOrmRelationPermissionStore` owns persisted relation reads for both cached
  runtime and uncached decisions in a single SQL statement joining the exact
  tenant/user, memberships, roles, and grants. `authorize_current_permission` evaluates
  those current grants on a host-supplied connection or transaction through the
  canonical tenant policy engine; it never
  consumes request snapshots and does not establish a revocation fence;
- `resolve_persisted_permissions_on` uses that same reader on a host-supplied
  connection or transaction; server authoritative reads delegate here;
- `read_user_membership_revision_on` reads the durable membership epoch under
  the caller's user mutation fence. Relation insert/delete/changed identity
  advances affected users atomically, independent of cache invalidation.
  See the [membership epoch ADR](../../../../DECISIONS/2026-11-27-rbac-membership-revision.md).
- `ensure_role_artifact_delegation_on` checks the exact locked destination for
  dynamic artifact grants. Admin creation/replacement requires direct-session
  `modules:manage` in both admitted and live ceilings if any are present.
  Invitations refuse such destinations at issuance and acceptance because the
  static role revision binding cannot witness dynamic grants. PostgreSQL
  restricted reads require READ COMMITTED and complete visibility; SQLite
  uses its writer fence. Source regression unrun.
- `ensure_user_artifact_management_on` protects the current target user in
  admin update/deactivation (including credential and status changes). All
  tenant memberships participate, not just the primary role or requested
  destination. Existing artifact grants require the same direct-session
  admitted/live module administration authority, even when dormant. The
  caller retains the user and ordered role fences; incomplete visibility
  and stale snapshot isolation fail closed. Self-service is unchanged.
- `SeaOrmArtifactPermissionAuthorizer::authorized_keys_on` reads exact
  runtime artifact grants only after the caller's user and role fences.
  PostgreSQL requires READ COMMITTED and complete visibility of all five
  joined relations, reserving their ACCESS SHARE modes with NOWAIT. Static
  role revisions do not witness artifact grant changes; a stale snapshot
  cannot authorize an effect. SQLite retains its existing writer fence.
  The direct artifact execution lease uses
  `authorized_keys_with_generation_on` to capture the same locked grant view
  plus the durable global generation. Later capability admission and
  postflight compare that generation even when the binding key is unchanged.
  Unrelated RBAC mutations conservatively invalidate direct leases; no global
  generation row lock is taken. Background/lifecycle authority is unchanged.
  This is not a substitute for the installation, policy or lease checks.
- `lock_invite_role_grant_binding_on` locks all issuer membership roles and
  the requested role in stable identity order and returns the locked role UUID
  alongside the canonical revision binding. Static grants and role identity changes advance the role
  epoch transactionally; see the [role epoch ADR](../../../../DECISIONS/2026-11-27-rbac-role-grant-revision.md).
  Migration 000006 adds PostgreSQL nonblocking BEFORE relation guards for
  surviving membership/grant revision parents, followed by referenced
  role/permission FK parents. The existing AFTER revision triggers remain
  the sole revision writers. Late contention returns SQLSTATE 55P03;
  roll back the entire transaction. Direct artifact grants and receipts
  also pre-lock actor, role and definition FK parents with KEY SHARE NOWAIT.
  This does not cover arbitrary bulk child-row acquisition or cascade waits
  before the trigger runs. No SQLite behavior or stored revision changes.
  PostgreSQL regression evidence remains unrun.
  `lock_actor_role_grants_on` uses the same ordered static-role fence as
  invitation grant binding, without requiring a destination role. The caller
  holds the actor user fence and owns the subsequent permission decision.
- `tenant_role_user_ids_query` owns exact persisted role-membership filtering for
  built-in and custom slugs. Native Leptos and GraphQL apply it before count and
  pagination. The query excludes cross-tenant subjects even when malformed
  membership rows exist; the displayed primary role is not a membership filter.
- authenticated request snapshots are inputs to the owner `PermissionResolver`
  contract. Single, any, and all permission decisions use the same tenant policy
  engine; the server never decides permission membership independently. Snapshot
  use preserves the request permission ceiling and does not prove current grants
  or an atomic revocation fence. Credential-bearing snapshots fail closed at
  their exclusive deadline or a fault of the shared Auth local clock; matching
  invalid scopes never fall back to persisted grants;
- `RbacRoleAssignmentDbWriter::remove_tenant_role_assignments_on` validates
  persisted subject tenancy and owns membership deletion inside the host transaction;
- `plan_persisted_user_role_mutation_on` reads and locks current target authority,
  exact assignments, and continuity facts. `ensure_user_authority_continuity_on`
  also covers status-only changes and removal; `replace_persisted_user_role_on`
  applies ordinary replacement before host commit and cache delivery;
- bounded cached permission resolution returns a typed unavailable error when
  generation-aware publication rejects every attempt; it never returns a rejected
  read or turns contention into a successful empty grant set. The default cache
  adapter methods do not provide generation guarantees. See the
  [cache-resolution decision](../../../../DECISIONS/2026-11-02-rbac-cache-resolution-consistency.md);
- `apps/server` owns only authenticated adapters, cache integration, transport
  extractors and observability; it no longer implements the persisted relation reader;
- GraphQL role query/mutation/types live in `rustok-rbac`; `apps/server` only composes roots and passes adapter role records to runtime persistence;
- `rustok-core` remains the owner of typed primitives (`Permission`, `Resource`, `Action`, `SecurityContext`);
- live authorization goes only through tenant policy evaluation, without a relation-only/shadow parity path;
- `RbacPermissionDecisionPort` resolves its tenant/user decision through the
  authoritative `PermissionResolver`; request claims are not used as an
  independent permission source;
- `RbacArtifactPermissionCatalog` is the durable owner adapter for immutable
  artifact permission vocabulary. One language-neutral definition owns scope,
  installation, module, release and permission identity; localized labels and
  descriptions live in the owner translation table with `VARCHAR(32)` locale
  storage. Registration normalizes every locale through
  `rustok_api::normalize_locale_tag`, rejects semantic duplicates after
  normalization, and stores only the canonical tag. Registration is idempotent
  and never writes `roles` or `role_permissions`. Its owner migrations are
  aggregated by `rustok-migrations::Migrator`, the installer and the CLI schema
  path used by production hosts;
- `RbacArtifactPermissionAssignmentService` owns explicit, idempotent
  tenant-role grants and revocations for that vocabulary in
  `rbac_artifact_role_permissions`. Grants and operation receipts reference the
  exact immutable permission definition and admitted scope, validate the exact
  installation and platform-or-tenant scope before writing, record the acting
  operator, and never mutate static `role_permissions`. Actual state changes
  flush the existing durable permission generation before event publication;
  no-ops and exact retries do not. New operations observe the exact grant
  under the retained role fence, distinguish a true no-op from suppressed
  DML, require exactly one affected row for a change and verify the requested
  postcondition before generation flush and publication. PostgreSQL requires
  READ COMMITTED, complete grant-table visibility and ROW EXCLUSIVE NOWAIT.
  Failure rolls back the receipt and operation-key witness as well as the
  grant. Actor identity and exact permission
  definition remain protected through commit;
- `SeaOrmArtifactPermissionAuthorizer` resolves a role-derived grant only when
  tenant, user, role, exact permission definition, admitted scope, installation
  and permission key all match. The platform artifact HTTP and command routes
  are runtime consumers; they never interpret a module-defined permission as a
  static `Permission` enum value;
- the operator-facing admin overview lives in `rustok-rbac-admin` and is structured as FFA `core` + native-only `transport` + `ui/leptos` adapter;
- new public RBAC surfaces and event contracts require synchronization of module docs, server docs and verification plan.

## Native module role grant protection

Native declarations are collected by the native registry and do not confer a
grant. The RBAC-owned `rbac_native_role_permissions` relation reserves a separate,
tenant/role-bound relation for exact grants. The existing RBAC control plane
exposes `setNativeRolePermission` for direct tenant administrators with
`modules:manage` in both admitted and locked live authority. The mutation
requires an enabled declaring module for a grant and permits explicit revocation
even when a declaration is dormant. Its tenant-scoped request UUID may be
replayed only against the exact original actor, role, key, and action. The
stored operation and its one durable generation advance are committed in
the same transaction as the change; no-op operations keep a receipt but do
not advance the generation. The maintenance migration
`m20261223_900001_preserve_native_grant_receipts` prevents receipt updates,
replacement and deletion while the tenant exists, including SQLite REPLACE.
Tenant retirement retains its existing cascade policy. Native commands
recheck their receipt after the grant and generation effects. Native/artifact
storage decisions also require an active tenant and active user. V1 does not
consume these native keys. The composed
host exposes `NativePermissionDecisionHandle` for native callers. It takes the
user and tenant from the live direct request, checks registered module ownership
and current tenant enablement, then resolves the exact persisted role grant under
the credential, composition and actor role fences. It does not carry permission
claims and it is not a write-transaction capability. The decision only locks
existing composition and rolls back its transaction, so a first read cannot
publish an initial lifecycle cursor and invalidate its own request snapshot.

### Focused external native HTTP regression

Run the RBAC smoke from a RusToK checkout with Python 3.11+, Rust, OpenSSL,
and PostgreSQL server tools available to a non-root user. It uses an isolated
worktree for the test composition and fresh loopback PostgreSQL for each run.
It does not change the original checkout or run the full CI suite.

```bash
(
set -e
runner="$PWD/crates/modules/rustok-rbac/scripts/smoke-external-native-rbac.py"
scratch="$(mktemp -d)"
trap 'if [ -e "$scratch/checkout/.git" ]; then git worktree remove --force "$scratch/checkout"; fi
      rm -rf -- "$scratch"' EXIT
python3 "$runner" prepare "$scratch/checkout"
(
  cd "$scratch/checkout"
  export RUSTOK_MODULES_MANIFEST="$PWD/.rbac-smoke-modules.toml"
  cargo tree --edges normal -p rustok-server --no-default-features \
    --features mod-external_classifieds -i external-classifieds-native
  CARGO_TARGET_DIR="$scratch/target" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 \
    cargo build --locked -p rustok-server --no-default-features \
      --features mod-external_classifieds --bin rustok-server
)
python3 "$runner" run --server "$scratch/target/debug/rustok-server" \
  --modules-manifest "$scratch/checkout/.rbac-smoke-modules.toml"
)
```

Use `--pg-bin` and optionally `--pg-share` if the PostgreSQL tools are not
discoverable through `pg_config`. The build and run must use the same module
manifest. The external fixture declares its own permission and uses the
public native decision port. The test logs in normally, requires the first
native read to deny without creating a lifecycle cursor (no retries), then
checks grant, revoke and replay. It exercises the native host, not promotion
admission or deployment. The generated fixture is never a production module.

The existing module-administration gate now covers roles with artifact or
native grants, both when listing eligible roles and while holding the role or
membership fences for an operation. An invitation carries no direct-session
authority and cannot convey a role with either kind of grant. Role deletion
must explicitly revoke native grants first; migration rollback refuses to
drop a nonempty grant relation. Static role grants and artifact release grants
are not changed by this preparation.

## Artifact authorization lifecycle and teardown

Artifact authorization rows fail closed under parent lifecycle changes:

- role, actor and permission-definition foreign keys use `ON UPDATE RESTRICT`
  and `ON DELETE RESTRICT`; a direct parent update or hard delete cannot leave a
  grant or idempotency receipt orphaned;
- tenant-scoped definitions may be referenced only with
  `permission_scope_key = tenant:<tenant_id>`; platform definitions use the
  explicit `platform` scope. A grant cannot bind one tenant to another tenant's
  definition even through a direct database write;
- language-neutral permission definitions are immutable after admission.
  Localized translations remain updateable and are removed with their owning
  definition only after authorization references have been removed;
- the current Auth Admin `delete_user` operation is account deactivation and
  redaction, not a hard user-row delete. Existing artifact grants and operation
  receipts therefore retain their actor identity;
- no public role or tenant hard-delete path may bypass RBAC. A future hard-delete
  workflow must run in one owner-coordinated transaction and remove dependent
  artifact operation receipts, then grants, then admitted definitions and
  translations when their installation is removed, before deleting role, user
  or tenant parents. Until that workflow exists, `RESTRICT` is the canonical
  behavior and a blocked delete is an integrity result, not a condition for a
  compatibility fallback or cascade.

## Observability and release gates

Canonical authorization signals:

- `rustok_rbac_permission_cache_hits`
- `rustok_rbac_permission_cache_misses`
- `rustok_rbac_permission_checks_allowed`
- `rustok_rbac_permission_checks_denied`
- `rustok_rbac_claim_role_mismatch_total`
- `rustok_rbac_engine_decisions_policy_total`
- `rustok_rbac_engine_eval_duration_ms_total`
- `rustok_rbac_engine_eval_duration_samples`

Canonical durable-invalidation signals:

- `rustok_rbac_invalidation_durable_generation` — database source-of-truth generation;
- `rustok_rbac_invalidation_applied_generation` — generation applied to this process;
- `rustok_rbac_invalidation_generation_lag` — signed durable minus applied generation; a negative value is a database regression;
- `rustok_rbac_invalidation_watchdog_running` — `1` while the supervised watchdog worker is running;
- `rustok_rbac_invalidation_watchdog_restarts_total{reason}` — bounded reasons `panic`, `unexpected_exit`, or `runtime_replaced`;
- `rustok_rbac_invalidation_database_read_errors_total` — durable-generation read failures after installation;
- `rustok_rbac_invalidation_recoveries_total{reason}` — bounded reasons `initial_sync`, `generation_advanced`, or `generation_regressed`;
- `rustok_rbac_invalidation_full_clears_total{reason}` — process-wide permission snapshot clears caused by the same bounded recovery reasons.

The invalidation metrics deliberately have no tenant, user, role, permission, session,
client, or cache-key labels. They describe process-level recovery state and must remain
bounded across replicas.

Release gates for changes in the module:

- update unit tests for changed domain logic;
- verify compatibility with server adapters;
- synchronize `README.md`, local docs and verification docs;
- do not reintroduce rollout-mode or a second live authorization path.

The GraphQL `update_role` grant-edit path uses the durable generation of actual
grant-link changes in the same transaction, flushing named deferred static
constraints on PostgreSQL before the credential deadline check. SQLite already
advances per row. Exact grant-set replays (including empty-to-empty) do not
rewrite links, advance grant revisions or reserve a marker. Authorization and
dormant-grant checks still run against the locked persisted set; orphan or
cross-tenant links cannot qualify as a no-op. Metadata-only edits do not
advance the marker. Incomplete grant inserts/deletes
reject the transaction. GraphQL role creation requires one inserted role row
even for an empty grant set. Creation and update read back the exact role
identity and metadata, and new/replaced or explicitly replayed grant sets are
checked against the typed persisted relation set before commit. No successful
DML count alone constitutes proof of the requested effect. Mismatch rolls back
role, grants and generation together; SQLite regression sources are unrun. The post-commit callback uses the resulting watermark. The server then clears its local
cache and attempts all-users fan-out; the generation watchdog can reconcile missed
notifications. This is eventual recovery rather than an outbox or synchronous
revocation fence; the added regression tests have not yet run. See the
[decision](../../../../DECISIONS/2026-11-02-rbac-graphql-grant-invalidation.md).

## Durable invalidation alert policy

The watchdog reconciles every five seconds. Operators should apply these baseline
thresholds and tune only after retaining workload evidence:

- warning when `rustok_rbac_invalidation_generation_lag > 0` for two consecutive
  polls (10 seconds); critical when it remains positive for 30 seconds;
- immediate critical when `rustok_rbac_invalidation_generation_lag < 0`, because
  the database generation has regressed below the process checkpoint;
- critical when `rustok_rbac_invalidation_watchdog_running == 0` for more than two
  seconds outside a controlled shutdown;
- warning when watchdog restarts increase by at least three in ten minutes;
  critical at ten in ten minutes or any sustained restart loop;
- critical after three consecutive durable-generation read failures or 15 seconds
  without a successful read after the generation table is installed;
- investigate every `generation_regressed` recovery or full clear. An
  `initial_sync` full clear is expected once per process start, while repeated
  `generation_advanced` clears indicate missed fast-path invalidations or listener lag.

## Durable invalidation incident runbook

### Redis outage or restart

1. Confirm authorization writes still commit and advance
   `rustok_rbac_invalidation_durable_generation`; Redis is not the authority.
2. Confirm the mutating replica applies the committed generation immediately.
3. Watch every other replica. Its positive generation lag must return to zero within
   two watchdog intervals under normal database availability.
4. If lag persists, inspect the watchdog-running gauge and database-read error
   counter before restarting anything. Restore database connectivity or the worker;
   do not reset the durable generation or introduce a Redis counter.
5. Verify a recovery and full-clear increment with reason `generation_advanced`,
   then recheck representative allowed and denied permissions through an approved
   authenticated operator path.

### Missed PubSub event

1. Record the durable and applied generation values and the affected replica.
2. Confirm positive lag is visible before reconciliation.
3. Confirm the watchdog clears process permission snapshots, advances the applied
   generation, increments `generation_advanced`, and returns lag to zero.
4. If the applied generation does not advance, treat the replica as unsafe for
   authorization traffic until the database read or watchdog failure is corrected.

### Generation regression

1. Treat any negative lag as a release-blocking database restore or topology error.
2. Freeze role and permission mutations while comparing the authoritative database,
   replicas and restore point. Do not lower an in-process checkpoint to match the
   regressed database value.
3. Confirm the watchdog records `generation_regressed` and clears all process
   permission snapshots.
4. Restore monotonic database state through the owned migration/repair path and
   verify every replica returns to zero lag before reopening control-plane writes.

### Canonical role repair

1. Produce the read-only repair plan first and review the affected system roles.
2. Execute the approved `rbac repair-system-roles --apply` command against the
   authoritative database.
3. Confirm actual static grant-link changes advance the durable watermark,
   including seeds of roles with no members. The CLI reports the flushed
   generation, not an extra reservation or a guessed increment. A no-op or
   a lost insert race must not claim another writer's change.
4. Confirm local invalidation occurs immediately and remote replicas recover to the
   committed generation without a restart.
5. Verify representative allow and deny decisions. Do not infer success only from
   the CLI exit code or Redis publication.

Single-role seed and grant paths order shared permission vocabulary keys by
(resource, action). Repair seeds only its own successful role insertion;
a concurrent winning persisted system role is left unchanged. The RBAC
generation reservation rejects non-integer SQLite storage and exhausted
counters, and returns the exact assigned successor. PostgreSQL reservation
uses nonwaiting table and singleton fences, matching the artifact grant trigger.
Explicit reservation also rejects active row-level security after reserving the
table mode, even when its policy permits the existing singleton. Contention
requires rollback and fresh admission, not a partial retry. GraphQL
role create/update/delete now preserve owner statement errors and use the bounded
rollback-only retry policy with fresh host prepare/lock and deadline checks.
Existing role IDs remain pinned; post-commit notification stays outside retry.
Host authority-port errors and uncertain commit are not replayed. SQLite regressions and
an opt-in PostgreSQL reservation contention test
(`RUSTOK_RBAC_TEST_DATABASE_URL`) are authored, not run. Full bulk
role/permission ordering and FK/trigger auditing remain open.

The current metrics and runbook make generation recovery observable, but a complete
single-incident chain from evaluator decision through relation state, cache snapshot,
durable generation and recovery action is still an open P1 in the implementation plan.

## Verification

- `cargo xtask module validate rbac`
- `cargo xtask module test rbac`
- `cargo test -p rustok-telemetry rbac_invalidation_metrics`
- `cargo test -p rustok-server --lib rbac_invalidation_generation`
- `node scripts/verify/verify-rbac-invalidation-observability.mjs`
- `node scripts/verify/verify-rbac-artifact-permission-tenant-integrity.mjs`
- targeted tests for permission resolution, tenant policy decisions and integration events

## Related documents

- [README crate](../README.md)
- [Implementation plan](./implementation-plan.md)
- [Event flow contract](../../../../docs/architecture/event-flow-contract.md)
- [Verification plan](../../../../docs/verification/rbac-server-modules-verification-plan.md)

### Architectural contracts & principal classification

- [Explicit principal-kind contract](./explicit-principal-kind.md)
- [Owner role mutation contract](./owner-role-mutation-contract.md)

### Verification, evidence & incident harnesses

- [CLI live system-role repair propagation evidence](./cli-live-repair-propagation-evidence.md)
- [Policy incident trace packet](./policy-incident-trace.md)
- [PostgreSQL concurrency evidence harness](./postgres-concurrency-evidence.md)
- [Two-process durable recovery evidence](./two-process-durable-recovery-evidence.md)
- [Two-process Redis restart recovery evidence](./two-process-redis-restart-evidence.md)

### Durable generation DML integrity and transaction tail

Migration 000012 preserves the seeded permissions singleton and requires
strictly increasing integer updates; direct deletion, insertion, PostgreSQL
TRUNCATE and SQLite replacement fail closed. Forward-only recovery jumps
are permitted; normal owner reservation remains UPDATE RETURNING +1. Upgrade
validates existing storage under a writer fence. Privileged DDL and restore
are outside ordinary DML enforcement. User-admin update resolves response role
and tenant before reservation. The generation-bearing Events write and final
live credential deadline check remain after reservation and must not acquire
new domain identities. SQLite and opt-in PostgreSQL regressions are unrun.

The host corroborates contiguous invalidation events with the current durable
marker under the shared reconciliation gate. An exact database generation and
contiguous process checkpoint still cannot prove the notification's target:
restore can reuse an offset for another mutation. Every in-order acknowledgement
therefore follows a namespace-wide clear, including the global request-scope
epoch and outstanding cache-fill fences. Disagreement requires the same clear
through the observed marker. An event ahead of the database returns an error
without acknowledging that offset. Read failure clears cached permissions and
fences outstanding fills without advancing the checkpoint. The originating
writer retains its known-target local invalidation; remote cache locality is
conservatively sacrificed until durable target identity is available. A restore
that reproduces an already-acknowledged generation without an observable
transition still requires coordinated recovery. Regression sources are unrun.

### Raw relation writes and cached decisions

Unscoped persisted permission resolution validates each cache hit and
accepted fill by exact tenant/user grant-set equivalence, then rechecks the
local token. A mismatch rejects the candidate; read failure is an authority
failure even with a warm entry. Raw spelling mismatches on unbound
candidates use the canonical typed reader, as on revision-bound candidates. A raw relation change no longer depends on the global
watermark or a pub/sub notification to be observed by the next such decision.
The extra database read is intentional; this does not revoke already admitted
request snapshots or make direct DML advance the recovery watermark. No new
global write locks or duplicate generation reservation are introduced.

### Permanent static authority identities

Migration 000013 backfills and retains an append-only UUID witness for each
existing user, role and permission and for every subsequent successful insert.
A deleted UUID cannot be reused, including SQLite same-ID REPLACE and alternate
text/blob UUID encodings; UUID updates are forbidden. Conflict-do-nothing and
rolled-back births consume nothing. Witnesses contain only kind and UUID, no
email, role slug or permission payload, and have no cascading foreign keys.
The SQLite witness table uses WITHOUT ROWID, preventing replacement through
an unrelated hidden row identity. PostgreSQL uses a nonwaiting per-identity
advisory fence for witness inserts.
The migration cannot reconstruct identities deleted before cutover, and does
not protect privileged DDL/restore, other authority kinds, or SQLite
natural-key REPLACE with a different UUID. Source regressions are unrun.

## Artifact catalog parent and batch lock order

Release admission visits permission keys and canonical localization keys in
sorted order, independent of caller ordering. Scoped projection orders its
release definition and translation reads by the same logical keys within a
backend. Migration 000016 guards installation-to-definition and both
translation FK edges with relation and exact parent KEY SHARE NOWAIT; metadata
updates with unchanged translation parent need no new lock. Existing artifact
grant/receipt guards also take parent relation locks NOWAIT. Contention rejects
the transaction with 55P03; retry only the complete owner transaction. SQLite
retains serialized writers and existing FKs. This is not a proof of arbitrary
bulk SQL or global deadlock freedom; PostgreSQL regression unrun.

The 000016 contention regression also installs the predecessor 000006
triggers and exercises the grant and operation receipt guards against each
actor, role and definition FK parent, with row/table contention and reentrant
owner admission. Cross-tenant FK substitution is rejected; source only.

## Artifact continuity preview authority

Migration `m20261201_000222_seal_artifact_release_vocabulary` seals the complete language-neutral
permission set for each release digest in
`rbac_artifact_release_permission_admissions`, including an explicit empty
set. The trusted manifest supplies the module and exact keys; repeat admission
can update localized copy but cannot add, remove, or rebind keys. PostgreSQL
uses a nonwaiting per-release transaction advisory fence at READ COMMITTED
with complete visibility and late table locks NOWAIT; SQLite reserves the
writer before reading. The seal and all definitions/translation writes commit
atomically. SQL guards reject sealed definition birth/removal, witness
replacement/removal and PostgreSQL truncation. No automatic legacy seal
backfill: drain old writers, re-admit each existing release from a trusted
manifest, requiring exact nonempty persisted release keys and every existing
scoped projection to match. Mismatches require operator reconciliation;
existing grants are not rewritten. Do not downgrade by deleting seals.

Projection and continuity require the durable seal and compare it with the
actual definitions; an unknown release is not an admitted empty release.
Projection also verifies the exact scoped definition set before commit.
Canonical admission and scoped projection now share the per-release gate
at READ COMMITTED (SQLite writer reservation), so release metadata replay
cannot interleave with its canonical projection. Projection verifies the
seal before creating the scoped identity. PostgreSQL reserves translation
read/write and scoped installation/definition/translation write relation
modes NOWAIT and rejects active RLS on these tables. Admission reserves
its translation write mode before any vocabulary mutation. Suppressed
localization writes reject admission or projection. Direct SQL metadata
writers remain outside the canonical release-gate contract.
Continuity observes the durable watermark and both seals/definitions in one
snapshot (PostgreSQL repeatable read or SQLite transaction). Equal admitted
empty sets may approve continuity without carrying any grants. The v2 receipt
digest remains unchanged; regenerate earlier previews under the new seal
contract. No wire-field change. The RBAC owner exposes
`RbacArtifactPermissionCatalog::revalidate_permission_continuity_for_commit_on`
for a caller-owned transaction's SQL-only tail. It rechecks sealed vocabulary,
flushes named deferred RBAC generation effects on PostgreSQL, takes the
current singleton with NOWAIT (SQLite writer reservation), and recomputes
the entire approved receipt without advancing the watermark. Reject stale or
altered evidence; rollback the whole owner transaction on error. Earlier
selection/role/grant/receipt locks must already be held and no earlier lock
or RBAC write may follow. This is a receipt/generation fence only: Modules
must still wire the actual grant carry/reconciliation, role-level authority
and rollback under the same transaction. The global recovery watermark
alone is not a complete grant or credential authorization witness. Privileged
SQL/restore and arbitrary scoped grant DML remain separate boundaries.
Source regressions are unrun.

## Artifact grant generation coupling

Migration 000017 advances the existing recovery watermark once per actual
artifact grant row birth, removal or authority-tuple update, independent of
entrypoint. Exact retries and unchanged authority tuples do not advance it.
PostgreSQL uses deferred constraint triggers and nonwaiting generation locks;
raw grant deletion and changed identity also take the affected roles in UUID
order with NOWAIT. PostgreSQL rejects active RLS on the global watermark and
requires its UPDATE to affect the singleton, matching the static grant trigger.
SQLite uses immediate row triggers under its single writer; both artifact and
static triggers abort the domain statement if the watermark UPDATE affects
anything other than one row. Source regressions model suppressed updates and
PostgreSQL watermark table contention; execution is pending.
The owner assignment does not perform a second explicit reservation. It flushes
only the two artifact generation constraints before the publisher enters the
Outbox tail, restoring deferred timing afterward. A conflicting generation
fence fails before publication; event, receipt, state and watermark roll back
together on transaction failure. Raw SQL still defers increments by default.
The
migration invalidates pre-cutover continuity receipts by advancing once and
requires a valid existing watermark. Drain old writers and deploy the matching
owner together. Static relation writes now have their own generation coupling
(000207); exact static reads/revisions remain separate. Arbitrary bulk SQL and
whole-transaction retry policy remain open. Regression sources are unrun.

## Process-local request snapshot revocation

Authenticated host scopes carry the cache epoch sampled before durable grant
resolution. A later targeted stripe or global advance, including delivery by
the existing invalidation listener/watchdog, prevents stale scope reuse or
unscoped fallback. Collisions are conservative denials; no per-actor map or new
persistent generation. Direct SQL without notification, remote commit latency
and in-flight transaction authority remain separate boundaries. Source tests unrun.

## Durable static request revision checks

The host retains the owner membership and role grant revision from admission.
Final human credential admission and scope-aware service/GraphQL checks
require both the original revision and effective coverage of the admitted
permissions from one owner statement, reusing the typed grant/revision
reader. Raw relation changes and ordinary ABA cannot pass a subsequent
matching check merely because no notification arrived; restored equal
counters cannot hide missing admitted grants. Module and OAuth restriction
may narrow the set, so coverage is not exact set equality. A changed or
unavailable observation invalidates the scope rather than refreshing it.
WebSocket revalidation also binds the revision. This adds a read, not a
transaction fence or independent restore witness; equivalent restored
authority and synchronous consumers remain separate boundaries.
Source regressions are unrun.

Matching authenticated scopes also check live tenant/account, recovery
revision, direct session deadline/revocation, or exact OAuth app/registration
and consent lineage. Service OAuth checks the admitted grant ceiling against
current app grants and token scopes without needing a user membership.
Observation errors invalidate the scope terminally. Async service, root and
explicit nested read gates reuse this check; no raw bearer is retained.
Final credential admission and the shared administrative transaction credential
fence also reject loss of email verification observed at admission, even
when verification is optional for new requests. The latter checks the already
locked actor and invalidates the matching scope on loss. Restoring verification
does not revive that scope. No additional database lock or query is required.
Continuous module policy, signing-key authority and atomic effect fencing
remain separate. Source regressions unrun.

Matching scope reads used for fallback now distinguish absent scope from
invalid authority in one fallible accessor, including a recheck after
cloning. The host's synchronous REST permission gates also verify the
original CurrentUser deadline and local epoch, and intersect effective
checks with any matching scope ceiling. This does not add a durable read
to synchronous gates or fence subsequent effects. Source regressions unrun.

GraphQL HTTP/WS executor data carries the original admitted scope. The
security extension requires that marker to match live task-local authority
and immutable AuthContext, including effective ceiling and credential facts.
Missing or substituted scope denies rather than falling back. Nested query
fields recheck local validity; selected mutations retain receipt serialization.
Root durable revision reads are unchanged; no per-scalar SQL read is added.
Explicit fresh nested reads now use a host-composed shared GraphQL authority
handle: Blog moderation and User live role/can/tenant name/custom fields
revalidate before and after reads. Blog preserves the admitted actor and
requires moderate plus list rather than escalating to System. User mutation
role and tenant name serialize the owner receipt. Unmigrated nested
consumers and continuous credential/module authority remain separate
boundaries. Source regressions unrun.

## Revision-bound permission cache publication

The Moka adapter binds grants to the original coherent static actor revision.
Cache fills and bound hits validate both the original grants and revision after
publication or lookup, respectively, and recheck the local epoch. The canonical
SQL comparison reads both in one statement. A raw spelling mismatch with an
unchanged revision falls back to a single typed grant/revision observation, using
the same permission parser as the normal reader. ABA is a miss; equal counters
with different grants after database replacement are also rejected. In an
opted-in cache, unbound nonempty candidates must refill; unbound empty hits
require absent subject evidence and exact empty-grant validation in the same
owner statement, including after publication. An adapter without a coherent
absence proof cannot accept a revision-aware unbound empty entry. Adapters
without revision support also require a fresh exact grant observation after
publication and a local token recheck; this does not add revision guarantees.
A revision-aware miss with absent subject evidence may
publish only empty grants: a nonempty read without a revision retries before
publication, even if the subject would again be absent afterward. Revision
storage counts toward the cache weight. Exact
validation is retained because database restore can reproduce counters; no
warm-hit speedup or commit-time fence is claimed. Source regressions unrun.

### Tenant-bound role labels and administrator continuity

Persisted role membership reads join the subject's tenant and the role's
tenant, excluding malformed cross-tenant links. The persisted role planner
distinguishes effective hierarchy rank from actual canonical system
`super_admin` membership: only the latter participates in last-active-admin
continuity. Custom-role replacement and status/removal checks use the same
membership predicate. Existing hierarchy and permission-ceiling checks remain.
Source regressions cover a malformed foreign membership and the distinction
between inferred rank and canonical membership; compilation and execution
remain pending.

### Artifact receipt contention

Owner assignment on PostgreSQL refuses a busy tenant/idempotency-key advisory
fence rather than waiting on the receipt unique index while holding role locks.
The lock is transaction-scoped and independent of actor and role. Definition
parent and receipt table admission are nonwaiting as well. The REST adapter
explicitly rolls back before returning `409 idempotency_in_progress`; callers
may retry the same key with fresh authority. The unique constraint still owns
receipt identity; direct SQL that bypasses the owner fence is not covered.
No commit error is automatically replayed. Source regressions are unrun.

### Administrator continuity under snapshot isolation (source only)

The continuity role is now a write fence, not just a row lock: the canonical
super_admin row receives an exact no-op update before counting remaining
active members. PostgreSQL REPEATABLE READ/SERIALIZABLE transactions whose
snapshot predates a committed continuity check cannot both authorize removals
from the old active set; serialization failure requires whole-transaction
retry. The no-op does not change grant_revision or the role's timestamp.
PostgreSQL user-administration and role-definition mutation admission reserve
the roles table ROW EXCLUSIVE mode with NOWAIT before locking role rows.
The standalone continuity counter repeats that reservation defensively before
its no-op UPDATE; an existing ROW SHARE/row lock does not authorize waiting
on an incompatible table-mode upgrade. Contention returns the typed database
error (55P03), requiring a whole-transaction rollback. All ordered role-union
entrypoints (including actor and invite reads) reserve roles ROW SHARE and
user_roles ACCESS SHARE with NOWAIT before the role query. Mutation entrypoints
retain the stronger roles ROW EXCLUSIVE reservation. This prevents a late
relation-lock wait after acquiring earlier user fences; UUID-ordered row
locking retains its existing semantics. SQLite retains its existing writer
fence. Persisted role planners and the
standalone status/removal continuity boundary reserve the existing target
membership, destination and continuity roles in canonical UUID order before
reading hierarchy or membership facts. Missing custom destination fails
closed. Callers must retain the transaction through the effect. Raw user
status DML bypassing the owner, privileged database maintenance, and complete
cross-owner lock ordering are not covered by this change. PostgreSQL
regression source authored; compilation and execution remain pending.

### Continuous static module-policy observation

Composed JWT admissions retain the owner-issued tenant policy identity,
composition revision and availability alongside the original grant ceiling.
Scope-aware async checks re-observe those facts without the TTL cache;
drift or unavailable evidence terminally invalidates the matching scope.
Final admission and existing WebSocket lease revalidation do not bootstrap
missing composition. This is observation-based, not a commit-time fence;
undetected tenant lifecycle ABA, raw-DML continuity and sync-only consumers
remain open. Source regression authored; compilation and execution pending.

### Permanent artifact operation key witnesses

Migration m20261127_000206_preserve_artifact_operation_witnesses retains the tenant/key identity independently of
cleanup of the detailed receipt and its actor/role/definition FKs. Existing
receipts are backfilled under a writer fence; previously deleted receipts
cannot be reconstructed. Receipt updates and truncation are rejected, while
ordinary cleanup DELETE remains legal. PostgreSQL raw receipt inserts/deletes
participate in the same nonwaiting advisory fence as owner writers. SQLite
uses canonical UUID witnesses, serialized writes and explicit ABORT guards
against REPLACE/IGNORE. A live receipt can still answer an exact retry; a
retired key rejects with HTTP 409 idempotency_receipt_retired, not a new effect.
Witnesses are permanent and contain the exact tenant/key, not full payload or
response; do not put secrets in idempotency keys. No automatic commit replay.
Privileged DDL/restore and previously lost history remain outside this guarantee.

### Lifecycle cursor continuity integrity

The tenant `module.lifecycle` cursor is durable security authority, not
disposable consumer progress. The Modules migration prevents ordinary DML
from deleting, replacing, moving or resetting that cursor, including SQLite
implicit REPLACE deletes through rowid or alternate UUID representations.
New lifecycle cursors start at zero with no digest; existing legacy
sequence-zero digests are preserved. An advance requires the exact next
integer sequence and a different valid digest. Exact no-op writes remain
legal. PostgreSQL TRUNCATE is rejected for the cursor table because it would
bypass per-row history; other consumers retain normal row mutation semantics.
Install with old writers drained, validate existing rows and reject
inconsistent identity/sequence evidence rather than reconstruct history.
Lifecycle cursors persist even after tenant removal; do not reuse tenant IDs.
The owner cursor remains the source of truth. No new generation table.
This does not couple direct tenant_modules edits to the cursor or prove that
a manually supplied successor digest describes the current policy; the
existing content observation remains necessary. Privileged DDL, restores
and pre-cutover lost history are not covered. Source regressions unrun.

### Static RBAC parent cascade admission

Migration `m20261128_000004_fence_rbac_static_parent_cascades` adds PostgreSQL BEFORE DELETE fences on users, roles
and permissions. Before native static FK cascades, reserve relation write
modes NOWAIT, reject incomplete RLS visibility and lock surviving user or
role revision owners in UUID order, then exact membership/grant children
in identity order. The parent DELETE already owns its row; reverse owner
acquisition must fail with 55P03 rather than wait. Existing child triggers
retain revision increments and deferred durable generation advancement;
no second generation writer is introduced. SQLite retains serialized
writes. Artifact FK RESTRICT, permission and role lifecycle rules, and the
absence of a public hard-delete workflow are unchanged. Other-owner and
tenant-wide cascades, parent acquisition and event delivery remain outside
this guarantee. PostgreSQL source regression unrun.

Migration `m20261201_000216_fence_static_revision_write_modes` also reserves the revision owner's
`ROW EXCLUSIVE NOWAIT` table mode in the membership/grant BEFORE guard,
not just `ROW SHARE`. The AFTER revision UPDATE must not upgrade a table
lock while holding relation rows. Read-only role/permission parents retain
`ROW SHARE`; row modes, RLS checks, FK actions and generation coupling are
unchanged. Cutover requires quiescent relation writers. Source regression
covers INSERT/UPDATE/DELETE under conflicting SHARE locks, compatible
read-only parent locks and rollback. PostgreSQL execution pending.

### Localized presentation write integrity

GraphQL built-in role metadata updates delegate to the same transaction-local
copy insertion, checked-revision CAS and exact readback primitives as the
presentation store. Omitted fields preserve the exact locale copy, including
an explicitly absent description. When writing a description creates a locale
copy, the omitted name is initialized from the same fallback name as the
directory, without altering the source copy. Grant-only updates never write
presentation copies. Mutation responses and the directory project the same
display name from the routed locale, including region and script tags, before
the mutation commits. Exact copy replays do not advance the revision. Concurrent copy
changes, exhausted revisions, suppressed or rewritten DML reject the enclosing
role transaction. Creation also verifies persisted copy rather than trusting
an INSERT result. The existing base role metadata contract is unchanged.
Source regressions are authored, unrun; PostgreSQL contention remains unverified.

Localized role/permission presentation writes are copy-only, tenant/resource/locale-bound operations. Creation relies on the persisted unique identity (duplicate creation returns `AlreadyExists`). Copy CAS checks a positive revision, advances it using checked integer arithmetic, and reads back the exact written copy within the same transaction before returning a committed result. An exact replay does not advance the revision; an exhausted revision rejects changed copy without mutation. Readback mismatches roll back the owner write. SQLite reserves the writer before observing the CAS revision. These checks do not change grant authority or the durable permission invalidation generation. Regression sources are present; runtime verification remains pending.

### Exact explicit generation successor

Explicit owner reservation observes the predecessor under the existing PostgreSQL NOWAIT singleton lock (SQLite reserves the writer before the read). It verifies both the returned and persisted generation equal exactly predecessor + 1 before exposing the marker. A rewritten or suppressed successor is a failed reservation: roll back the entire owner transaction, never publish or retry the reservation alone. Deliberate forward-only recovery and deferred relation-owned generation triggers retain their separate contracts. SQLite and opt-in PostgreSQL regression sources are unrun.

### Exact relation-owned generation successor

Migration `m20261201_000233_verify_relation_generation_successor` replaces the existing static and artifact generation trigger implementations in place, including upgraded databases. PostgreSQL retains the deferred trigger identities, complete visibility and late table/row NOWAIT fences, and compares the locked predecessor, UPDATE RETURNING, and persisted successor. SQLite uses an empty command view with an INSTEAD OF INSERT trigger to carry the expected successor through the update and readback without another counter or persistent staging row. Every actual relation effect must advance exactly one; suppression, corruption, exhaustion or rewritten storage aborts the relation statement (PostgreSQL: deferred flush/commit). Exact no-ops remain unchanged. Deliberate direct forward-only recovery of the watermark remains separate; the view cannot assign an arbitrary generation. This does not constitute a privilege boundary against DDL or a database restore. SQLite and opt-in PostgreSQL regression sources are unrun.

### Late continuity and delegation lock admission

PostgreSQL standalone administrator continuity now reserves `users` and `user_roles` ACCESS SHARE NOWAIT and the exact canonical coordinator row FOR UPDATE NOWAIT before the existing no-op coordinator write. The late exact-role delegation helper reserves roles ROW SHARE and static grant/permission ACCESS SHARE NOWAIT before its FOR UPDATE NOWAIT lookup. This protects both row and table lock boundaries while retaining the ordered role-union admission and continuity write fence. A 55P03 remains a typed owner statement failure requiring whole-transaction rollback; do not retry an individual lock. SQLite and the durable generation contract are unchanged. This is a scoped lock-order improvement, not a global deadlock-freedom proof. PostgreSQL contention regression sources are unrun.

### Bulk repair and bootstrap lock phases

Bulk system-role repair now creates all missing roles (tenant UUID / role slug order), then prepares the union of missing permission keys in tenant/resource/action order, and only then seeds role links. Existing roles and concurrent winners remain untouched. Apply requires a real DatabaseTransaction, reserves PostgreSQL participating table modes NOWAIT and tenant FK parents KEY SHARE NOWAIT; SQLite reserves its writer before discovery. Bootstrap separately reserves exact role read/write and reconciliation table modes NOWAIT and checks late tenant FK parents without waiting. This closes the repair role-birth-after-vocabulary inversion and selected late bootstrap relation waits, not every possible concurrent unique-index wait. Roll back the complete owner transaction on failure. No new schema or global lock namespace; source regression tests are unrun.

### Artifact operation receipt and witness admission

Artifact assignment reserves PostgreSQL actor/role relation modes and exact parent rows with NOWAIT before definition/operation admission. Receipt creation and replay require READ COMMITTED and complete receipt/witness visibility, reserving the witness write mode before lookup. The owner checks the exact persisted operation UUID and command plus permanent witness before grant DML or event publication. A receipt lacking its witness cannot acknowledge a retry; suppressed or contradictory persistence aborts the owner transaction. Retired keys remain non-reusable; exact completed retries remain silent. This is an owner-boundary check, not protection against privileged DDL or a full cross-owner lock-order proof. SQLite regression source authored; tests unrun.

### Catalog preview visibility and translation readback

Artifact continuity preview reserves release vocabulary read modes before the RBAC watermark ACCESS SHARE NOWAIT and rejects active PostgreSQL RLS on the watermark. It retains a single REPEATABLE READ snapshot and does not advance or lock the generation row for write; commit revalidation remains a separate late write fence. Release admission and scoped projection now verify each requested translation's persisted label and description under the owner transaction after its upsert, rejecting a rewritten or missing copy before success. Existing localization replay/merge semantics are unchanged. SQLite rollback and opt-in PostgreSQL relation contention regression sources are unrun. The Modules security epoch is a separate owner authority; this change does not establish a global cross-owner ordering proof.

### Exact static relation revision successors

Migration `m20261201_000241_verify_static_relation_revision_successors` replaces existing membership and grant relation revision writers in place. Each surviving affected user or role must persist exactly predecessor + 1; a transfer advances both distinct owners once, an exact no-op advances neither. Suppressed or rewritten updates abort the relation statement and its generation effects. A deleted cascade parent needs no revision. PostgreSQL retains the parent fences, checks complete visibility, and reserves the revision write mode and exact owner rows with NOWAIT. SQLite uses empty command views to verify the exact successor without persistent staging state. Global invalidation generation and role-identity-only revision logic remain separate and unchanged. Quiesce relation writers for cutover. This is not a DDL/restore boundary or proof of global lock ordering. SQLite and opt-in PostgreSQL regression sources are unrun.

### Exact role identity revision successor

Migration `m20261201_000242_verify_role_identity_revision_successor` binds each actual change of role tenant, slug or system flag to exactly OLD.grant_revision + 1. Identity mutation must not supply a separate revision change; presentation updates and exact identity replays do not advance it. PostgreSQL retains the same-row BEFORE guard, validates the final row and revision in an AFTER trigger, and rejects incomplete RLS visibility. SQLite reuses the 000241 revision-step command view for the checked nested write. Overflow, suppression of the nested update, or detected rewritten revision rolls back the identity change and associated generation effect. Direct monotonic revision-only maintenance remains separate. No extra durable counter, no new lock rank; quiesce role writers at cutover. This is not a DDL/restore boundary or proof of arbitrary custom-trigger ordering. SQLite and opt-in PostgreSQL regression sources are unrun.


## Direct SQL parent identity and role lifecycle

The database protects the same role lifecycle invariants as the GraphQL owner.
A role cannot be deleted while any user membership remains; the canonical
`super_admin` row cannot be deleted or re-keyed; system-role tenant/slug and
`is_system` identity are immutable. Unassigned non-break-glass roles remain
deletable, including seeded defaults. Role updates cannot replace another row
through SQLite `UPDATE OR REPLACE`.

SQLite `INSERT OR REPLACE` conflicts abort the entire statement before a
parent can be deleted; PostgreSQL's BEFORE INSERT guard declines the conflicting
row. Bootstrap re-reads the canonical winner after the SQLite statement
conflict or PostgreSQL no-op. Explicit deletion followed by a separate
new insert remains a distinct operation; permission deletion continues to
cascade grant removal through the existing revision and generation triggers.

## Tenant parent cascade admission

Migration `m20261203_000006_fence_rbac_tenant_parent_cascades` adds the RBAC
owner's outer tenant-delete fence. PostgreSQL reserves relation modes with
NOWAIT and locks the tenant's users, roles, permissions, memberships,
role-permission grants and artifact-role grants in stable order. Active RLS or
a busy child fails closed; a row in another tenant is not part of the fence.

After the complete child graph is locked, the RBAC owner explicitly deletes
static `user_roles` and `role_permissions` rows before native parent FK
actions. The normal membership/grant revision and deferred permission
invalidation-generation triggers observe those real mutations; no second
counter or synthetic generation path is introduced. A future tenant-delete
command must flush the deferred generation before publishing through Events.

Artifact-role grants are owner-managed rows with restrictive tenant-scoped
parent FKs. The cascade guard fences the canonical artifact permission IDs
and rejects active grants before the FK action. Explicit revocation removes
the grant, but retained operation receipts still restrict parent deletion
until an owner-coordinated archival workflow exists. Artifact operation
witnesses and RBAC identity witnesses remain retained. The reserved
`super_admin` identity continues to reject tenant hard deletion; no role
identity is rewritten to make a cascade succeed.

For installations that already recorded the cascade migration with the
legacy PostgreSQL function, apply
`m20261210_000002_refresh_rbac_parent_cascade_function` through the normal
migration runner in a maintenance window. It transactionally replaces the
installed function in place, keeping the trigger bindings and all rows.
Fresh installs use the same function body; SQLite does not change.

SQLite keeps its serialized-writer contract and uses the same owner trigger
for static relation teardown and active artifact-grant rejection. Source
regressions cover PostgreSQL busy rows/table modes, unrelated-tenant
isolation, grant rejection, receipt retention, static permission-generation
advancement and SQLite teardown; execution and scoped compilation remain pending.

Both RBAC admin hosts verify the owner's complete canonical grant set in a
creation or grant-replacement receipt. A receipt for the correct role with
missing or extra grants is unconfirmed, and the editor must not replay it.
Catalog recovery suspends assignment-history visibility until the original
scope has a fresh owner read confirming that capability.
