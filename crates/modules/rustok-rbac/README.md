# rustok-rbac

## Purpose

`rustok-rbac` owns the tenant-scoped policy authorization runtime for RusToK.

## Cache consistency failures

Generation-aware cached permission resolution discards relation reads rejected by
every bounded publication attempt and returns the typed
`PermissionCacheResolutionError::Invalidated`. It does not grant those permissions
or fabricate an empty successful grant set. Store errors remain distinct. This
local check is not a commit-time revocation fence or a guarantee for cache adapters using default non-generation-aware methods.
See [the cache-consistency decision](../../../DECISIONS/2026-11-02-rbac-cache-resolution-consistency.md).

The persisted SeaORM reader resolves the entire tenant/user membership and
static-grant graph in one SQL statement, for both cache misses and uncached
authorization. A statement snapshot prevents mixed membership/grant reads; it
does not fence subsequent revocation. A cached candidate is validated against
the exact persisted permission pairs in a fresh statement before returning a
hit, followed by a local token recheck. This handles direct SQL and missed
notifications without adding a global write lock. Cache hits still incur a DB
query; a mismatch triggers the typed relation read and conditional publication.
Every accepted fill is confirmed against persisted grants before returning
and rechecks the local token. Revision-aware fills validate the original
grants and revision together; unbound fills validate exact typed grants. Unbound nonempty candidates in
an opted-in cache are misses; unbound empty hits require absent subject evidence. Equal counters after a database
replacement cannot alone validate a fill. Noncanonical but parseable grant
spellings use a coherent typed fallback; source regressions are unrun.
The durable invalidation generation remains the owner mutation/recovery
watermark, not a complete raw-DML change feed.

## Responsibilities

- Provide `RbacModule` metadata for the runtime registry.
- Resolve effective permissions from relation data.
- Own persisted relation reads and tenant membership deletion; server adapters
  delegate mutations inside the host transaction.
- Own transaction-backed role-mutation fact collection, exact assignment checks,
  and active-super-administrator continuity for role/status/account changes.
- Evaluate permission checks through the single live policy engine.
- Publish the typed `settings:*` and `logs:*` platform-admin surface used by server adapters.
- Own explicit tenant-role grants for immutable artifact permission keys without
  extending the static `Permission` enum or writing `role_permissions`.
- Own the RBAC relation-integrity, durable invalidation-generation and user
  membership revision migrations. The membership revision is distinct from the
  cache generation.

## Interactions

- Depends on `rustok-core` for permission vocabulary and module contracts.
- Used by `apps/server` through `RbacService`, RBAC extractors, and permission-aware
  `SecurityContext` creation.
- Owns its GraphQL role query/mutation/types under `rustok_rbac::graphql`; `apps/server`
  only composes those roots and provides a role-writer adapter to the runtime persistence layer.
- Exposes a module-owned Leptos admin overview through `rustok-rbac-admin`.
- Other runtime modules do not need a direct dependency on `rustok-rbac`; they publish typed
  permissions via `rustok-core`, and server transport layers enforce them through this module.
- Consumers of the decision port can import it from [`rustok-rbac-ports`](ports/README.md)
  without linking the owner engine. V1 only checks built-in platform permission keys.
- Manual role-based authorization in `apps/server` is not part of the live contract.

## Entry points

- `RbacModule`
- `RuntimePermissionResolver`
- `SeaOrmRelationPermissionStore`
- `authorize_current_permission`
- `resolve_persisted_permissions_on`
- `PermissionResolver`
- `authorize_permission`
- `authorize_any_permission`
- `authorize_all_permissions`
- `has_effective_permission_in_set`
- `RbacArtifactPermissionAssignmentService`
- `SeaOrmArtifactPermissionAuthorizer`
- `graphql::RbacQuery` / `graphql::RbacMutation` (feature `graphql`)

## Docs

- [CRATE_API.md](CRATE_API.md)
- [Module docs](./docs/README.md)
- [Platform docs index](../../../docs/index.md)

## Authorization model (canonical)

- The persisted relation graph (`roles`, `permissions`, `user_roles`,
  `role_permissions`) is the only source of truth for grants. Static built-in
  role permission sets in `rustok-core` are bootstrap defaults for new tenants
  only; after seeding, tenant grant changes are legitimate persisted state.
  System-role repair (an explicit operator action) restores missing default
  roles with their bootstrap grants and never rewrites an existing role's
  grants, including when a concurrent initializer wins the missing-role
  insert. Dry-run plans and consistency reports use coherent read snapshots.
  Repair verifies all newly seeded role identities and exact grants after the
  full grant-write phase. The CLI rejects malformed tenant scope and
  conflicting apply/dry-run flags before connecting; committed repairs report
  subsequent report-output failures separately from uncertain commit outcomes.
  Consistency diagnostics count users lacking a valid tenant-local membership
  and malformed static permission links on custom as well as system roles. Only a successfully inserted role is seeded; single-role vocabulary
  materialization uses the same ordered (resource, action) keys as control-plane
  grant writes. Repair is not part of the normal request flow, so roles deleted through
  the control plane stay deleted. GraphQL and native role overview use the same
  read-only owner query; listing an empty tenant never runs repair. Role rows,
  tenant-scoped grants and localized display names share one SQL statement.
  Both transports order system roles first, then by slug. Static grant keys in
  role overviews, mutation responses, dormant retention checks and the GraphQL
  catalog use the same typed decoder as authorization. Parseable aliases are
  projected canonically; malformed stored static grants fail closed. Catalog
  collisions prefer metadata from the canonical stored spelling. GraphQL's
  base catalog and the generic tenant selection vocabulary both consume
  `rustok_api::Permission::CATALOG`, generated from the named constants.
  The static vocabulary is independent of seed grants and does not authorize
  any operation. Persisted typed grants outside the advertised base remain
  visible through the GraphQL tenant overlay.
- The decision engine is the platform's own set-based evaluator over the
  resolved permission set (see
  `DECISIONS/2026-02-26-rbac-relation-source-of-truth-cutover.md`).
- Default roles (`super_admin`, `admin`, `manager`, `customer`) are seeded
  as database records per tenant from the bootstrap defaults in `rustok-core`
  and are thereafter owned by the database. Only the super administrator
  role can never be deleted (break-glass account protection; its grant set
  is also immutable through the GraphQL control plane). Every other role —
  the seeded defaults and custom roles alike — can be renamed, have its
  grants edited within the actor's authority ceiling, and be deleted while
  it is not assigned to any user. Role mutations validate every grant
  against the canonical permission vocabulary and the actor's own
  effective authority ceiling. Database guards additionally prevent deletion
  of assigned roles, deletion or re-keying of the break-glass role, system-role
  identity mutation, and natural-key replacement of role/permission parents
  through SQLite REPLACE or PostgreSQL conflict-upsert paths.

## GraphQL role-grant invalidation

Artifact permission assignments publish sealed audit events on the owner
transaction through the Events publisher supplied by the host.

A supplied `updateRole.permissions` replacement advances the durable RBAC
permission generation in the same transaction as the grant write. After commit,
a generation-aware host callback supports cache clearing and best-effort fan-out;
its compatibility default calls the legacy membership callback. Recovery is
eventual and depends on healthy generation watchers; this is not a transactional
outbox or a revocation fence. A listener clears the namespace before acknowledging
an in-order generation: the scalar watermark does not prove which target changed,
including after restore and generation reuse. The committing writer may still
invalidate its known local target. Equal-checkpoint restore needs coordinated
recovery. Metadata-only edits do not advance the generation.
Actual grant-link changes use the static relation triggers' resulting
watermark: PostgreSQL flushes the named deferred constraints before commit,
SQLite has already advanced. Exact grant-set replays, including empty-to-empty,
do not rewrite links or advance the marker. GraphQL creation and update verify
the persisted role definition, and grant creation/replacement reads back the
exact typed relation set (including empty sets and duplicate-link detection).
Suppressed or rewritten effects reject the entire transaction before notification.
SQLite regression sources are authored, unrun.
The explicit reservation is a late transaction-held row write returning its exact
successor and rejecting invalid or exhausted integer storage. Explicit owner reservation observes the predecessor under the existing PostgreSQL NOWAIT singleton lock (SQLite reserves the writer before the read). It verifies both the returned and persisted generation equal exactly predecessor + 1 before exposing the marker. A rewritten or suppressed successor is a failed reservation: roll back the entire owner transaction, never publish or retry the reservation alone. Deliberate forward-only recovery and deferred relation-owned generation triggers retain their separate contracts. SQLite and opt-in PostgreSQL regression sources are unrun.
PostgreSQL
reserves its table and singleton with NOWAIT: contention aborts the owner
transaction instead of waiting below earlier domain locks. Driver errors remain
typed for transaction owners. The standalone committed replacement retries
only classified pre-commit failures after explicit rollback; it is not a
request credential re-admission protocol. Never acquire
new earlier-ranked tenant/credential/user/role/grant/receipt identities after
reserving it. Bulk lock-order verification remains open.
[ADR](../../../DECISIONS/2026-11-02-rbac-graphql-grant-invalidation.md).

## Module availability (dormant grants)

Modules own slices of the permission vocabulary; roles are tenant records
that mix grants across modules. Disabling a module for a tenant never
deletes or hides roles or their grants — the module's grants become
*dormant*:

- **Enforcement:** the host strips dormant grants from the request
  permission snapshot at authentication time (`PermissionAvailability`), so
  disabling a module immediately revokes its capabilities everywhere, while
  the persisted grants reactivate unchanged when the module is re-enabled.
  A composed host completes registry ownership against the built-in typed
  vocabulary: an absent optional domain stays dormant rather than becoming
  platform-core. Content consumes Blog/Forum permissions for orchestration;
  those domain resources still require their owning module. Unowned legacy
  host and generic scaffold resources remain core until declared by a module.
  Undeclared actions inherit resource availability (including `messages:manage`).
  A `manage` grant is dormant if any declared action on its exact resource
  has a disabled owner; a plain permission set cannot represent a partially
  active wildcard. Explicit active concrete grants remain usable. The status
  reports a deterministic blocking module for a shared resource. Existing
  persisted grants are not rewritten. This protects new filtered snapshots,
  not a synchronous revocation fence for already admitted effects.
- **Control plane:** `platformPermissions` annotates every permission with
  `moduleSlug` / `moduleStatus` (`core` / `enabled` / `disabled`), and
  `RoleInfo.inactivePermissions` lists a role's dormant grants so operators
  see the state instead of discovering it. The admin UI renders dormant
  grants greyed out.
- **Mutation guard:** creating a role with dormant grants, or adding a new
  dormant grant to an existing role, is rejected. Dormant grants already on
  a role are preserved across saves — removing them is an explicit operator
  decision, never a side effect of saving.
- Native role bootstrap and GraphQL role and permission reads use the same
  uncached host policy provider for the routed tenant. A composed host that cannot
  resolve ownership or effective tenant policy rejects the reads rather than
  presenting every grant as dormant, missing, or core. A deliberately
  uncomposed GraphQL host may omit the provider and use its core catalog.
  Native bootstrap also uses the host's protected read scope: the original
  middleware admission is checked before and after catalog loading, including
  detached SSR document resources. Revoked or missing authority cannot release
  materialized role data. GraphQL direct control-plane reads require non-nil
  user and session IDs; HTTP query delivery already revalidates completed
  reads. Mutations retain their existing commit-time fences and receipts.

## Known Limitations / Pending Implementation

The server appends exact previous and new assignments for interactive
replacements in `rbac_role_assignment_history`. Apply the owner migration in
a maintenance window before deploying the updated writer. There is no backfill.
Next Admin and Leptos display the read-only history for direct sessions with
both `logs:list` and `users:manage`. The owner revalidates the same session and
permissions before and after each tenant-bound page. No export is exposed.
PostgreSQL runtime evidence remains tracked in the
[implementation plan](docs/implementation-plan.md#p1--operator-parity-and-lifecycle).

Role deletion cannot revoke artifact grants or erase their operation receipts.
Roles with retained artifact permission history remain undeletable until the
owner-coordinated archival workflow is available.

The GraphQL role-assignment adapter binds the exact admitted direct-session
credential to the typed Auth user-administration context. The host
corroborates it with the valid request scope; grant-only production
administration is denied. Role
definition create/update/delete and the host REST artifact grant/revoke
routes now require the host transaction authority port on the RBAC owner
transaction. Lock the direct session, current static module policy and
the actor/target role union before evaluating live grants; require the
admitted permission ceiling and a final credential deadline before commit.
The returned locked permission set is the effective intersection of admitted
and live grants (including manage wildcard narrowing). At least one identical
management alternative must survive both checks; a newly acquired alternative
cannot replace a revoked one. The GraphQL owner also applies its admitted
ceiling to the adapter result. Missing host authority denies writes. Artifact operations retain their
exact registered scope, idempotency receipt and transactional event. Every
actual artifact grant or revoke advances the existing durable RBAC generation
in the same transaction; exact retries and state no-ops do not. Missing,
negative or exhausted generation state denies changes. The owner protects
actor identity before roles on PostgreSQL and retains the exact immutable
permission definition through commit. This
does not establish artifact-runtime entitlement or global inter-module
lock ordering; compile and contention evidence remain pending.

- **Role assignment replaces all tenant memberships with a single role.**
  GraphQL `assignUserRole` requires the selected tenant role UUID and slug
  (`roleId` and `roleSlug`) for both built-in and custom roles. The host checks
  the exact selection in the mutation transaction. Built-in assignments
  enforce the canonical role hierarchy; custom roles require each grant to
  fit within the actor's effective permissions. Target-management and
  last-super-administrator continuity rules still apply. The read path unions
  all persisted memberships, but assignment converges them to one tenant role.
- **`BuiltinTenantRbacCatalog` publishes platform defaults, not tenant
  state.** The synchronous `TenantRbacCatalog` contract cannot read the
  database, so it exposes the built-in role vocabulary. Tenant-persisted
  roles (including custom roles) are available through the GraphQL `roles`
  query. A database-backed tenant catalog is pending.
- **`SecurityContext::system()` is a trusted-runtime-only constructor.** It
  carries the static super-admin bootstrap set and must only be built by
  platform composition code, never from request data.

### Read-only static authority revisions

The owner exposes a single-statement membership/role-grant revision snapshot
for admission checks that span multiple relation reads. This is an optimistic
change detector, not an acquisition of the role/user mutation locks or an
authorization decision. Missing/invalid epochs fail closed; membership and
role-grant ABA remain visible. Artifact grants and module policy are separate
authority domains. Final human credential admission and asynchronous scope
revalidation also require the original effective permissions to be covered
by persisted grants in the same statement as the revision observation.
Equal revisions after restore do not prove grant coverage. OAuth/module
narrowing is preserved; no newly granted permission enters the old scope.
This is not a database-incarnation identity or an effect-time fence.

### Standalone role writer ordering

PostgreSQL standalone replacement takes the target user fence, then the
existing target membership, destination and SuperAdmin continuity roles in
canonical UUID order before per-role checks. Bootstrap assignment fences
the user and exact system role before touching shared permission vocabulary;
a late role conflict fails via NOWAIT. Lazy missing-role creation and bulk
repair remain outside a complete cross-owner ordering proof. PostgreSQL
regression evidence is authored but unrun.

### User administration role lock set

The host user-admin transaction can lock actor and target membership roles,
requested destination and existing SuperAdmin continuity role in one
UUID-ordered owner query. Existing users must be locked first; SQLite callers
must hold the write fence. The result indicates whether the requested role
exists in the locked set. This is not itself authorization and does not
establish a universal lock order for all RBAC or artifact writers.

Migration 000012 protects the permanent RBAC cache watermark from direct SQL
insertion, deletion, replacement and non-increasing or non-integer updates.
Normal reservations advance by one; deliberate forward-only recovery may skip
values. Missing/corrupt predecessor storage requires offline recovery.
Privileged DDL and database restoration remain separate. Tests unrun.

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

Artifact catalog admission orders permission keys and normalized localization
keys; projection reads the corresponding persisted keys in order. Migration
000016 rejects late PostgreSQL catalog FK parent waits and adds nonwaiting
relation admission to artifact grant/receipt guards. SQLite retains its
serialized writer and existing FKs. PostgreSQL regression authored, unrun.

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
Suppressed localization writes reject admission or projection.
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

Migration 000017 couples actual artifact grant SQL changes to the existing
RBAC watermark, including direct INSERT/DELETE and changed grant identity.
PostgreSQL defers advancement to commit and rejects late role or watermark
contention without waiting. Active PostgreSQL RLS on the global watermark or
a suppressed UPDATE fails the transaction. SQLite advances under its writer
reservation and both static and artifact triggers verify exactly one updated
watermark row. Source regressions are unrun.
The owner no longer explicitly reserves a second generation for artifact
assignment. Cutover advances once to invalidate older continuity receipts.
Static direct relation generation coupling and runtime verification remain open.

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

### Administrator continuity under snapshot isolation (source only)

The continuity role is now a write fence, not just a row lock: the canonical
super_admin row receives an exact no-op update before counting remaining
active members. PostgreSQL REPEATABLE READ/SERIALIZABLE transactions whose
snapshot predates a committed continuity check cannot both authorize removals
from the old active set; serialization failure requires whole-transaction
retry. The no-op does not change grant_revision or the role's timestamp.
SQLite retains its existing writer fence. Persisted role planners and the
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

## Static relation durable invalidation (2026-11-27)

Migration m20261127_000207_couple_static_relation_generation advances the existing global recovery watermark for actual
membership and static grant inserts/deletes, authority-tuple updates and
role tenant/slug/system identity updates. Cascades use the same row triggers;
metadata and exact tuple updates do not advance it. PostgreSQL defers the
increments to commit by default and refuses contested watermark table/row
locks with NOWAIT. SQLite advances inside the serialized statement. Existing
membership and grant revision witnesses are unchanged. Cutover advances once.
Standalone committed replacement and Auth admin role updates flush only the
named deferred static constraints at the SQL-only tail (SQLite already
advanced) and use the resulting generation instead of reserving an extra
marker. Status-only updates still reserve explicitly. GraphQL replacement now uses the relation-owned watermark for actual grant
changes; repair notification markers remain conservative additional
advances pending consumer migration. Generation is a recovery watermark, not
an operation counter; gaps require namespace-wide reconciliation. Drain old
writers before applying. No uncertain commit retry. Source tests unrun.

PostgreSQL static relation parent deletion now fences exact membership/grant
children and surviving revision owners without waiting. Deferred durable
generation advancement is unchanged. This does not implement a public hard
user/tenant delete workflow or change artifact RESTRICT constraints. Source
regression unrun; tenant-wide and other-owner FK edges remain open.

### Localized presentation write integrity

GraphQL built-in role metadata updates delegate to the same transaction-local
copy insertion, checked-revision CAS and exact readback primitives as the
presentation store. Omitted fields preserve the exact locale copy, including
an explicitly absent description; fallback metadata is used only when no copy
exists. Exact copy replays do not advance the revision. Concurrent copy
changes, exhausted revisions, suppressed or rewritten DML reject the enclosing
role transaction. Creation also verifies persisted copy rather than trusting
an INSERT result. The existing base role metadata contract is unchanged.
Source regressions are authored, unrun; PostgreSQL contention remains unverified.

Localized role/permission presentation writes are copy-only, tenant/resource/locale-bound operations. Creation relies on the persisted unique identity (duplicate creation returns `AlreadyExists`). Copy CAS checks a positive revision, advances it using checked integer arithmetic, and reads back the exact written copy within the same transaction before returning a committed result. An exact replay does not advance the revision; an exhausted revision rejects changed copy without mutation. Readback mismatches roll back the owner write. SQLite reserves the writer before observing the CAS revision. These checks do not change grant authority or the durable permission invalidation generation. Regression sources are present; runtime verification remains pending.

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
