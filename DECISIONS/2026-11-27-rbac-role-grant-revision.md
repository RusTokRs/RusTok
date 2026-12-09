# Durable RBAC static role grant revision

- Date: 2026-11-27
- Decision status: Accepted
- Implementation status: In progress
- Owners: RBAC (static grants), Auth (invite binding)
- Extends: [Membership revision](2026-11-27-rbac-membership-revision.md)
- Supersedes: None
- Superseded by: None

## Context

Removing and restoring a static role grant can revive recorded security authority when the
resulting permission set has the same digest.

## Decision

A nonnegative signed 64-bit epoch on roles advances in the same transaction
as each actual role_permissions insert/delete/identity-changing update,
including cascade deletion. Role slug, tenant and system flag changes
advance it; presentation-only writes do not. Overflow and decrease fail
closed. Permission identity (id, tenant, resource, action) is immutable:
create a new permission and replace links instead of changing its meaning
in place. PostgreSQL forbids truncating role_permissions. Trusted maintenance
must not disable triggers or use SQLite REPLACE on parent roles/permissions
or conflict-update parent identities. Migration 000013 enforces permanent
user, role and permission UUID non-reuse in ordinary DML, including same-ID
SQLite replacement. Existing owner writers retain explicit insert-do-nothing
and delete/update. The append-only witness records only kind and UUID,
not live authority or a global generation, and cannot reconstruct identities
deleted before cutover. Migration `m20261201_000243_guard_static_parent_identity` closes the
natural-key replacement gap for both roles and permissions: an INSERT that
would replace an existing (tenant, slug) or (tenant, resource, action) row
with a different UUID aborts the entire SQLite statement before REPLACE can
delete the existing parent; PostgreSQL's BEFORE INSERT guard returns no row
for the same case. Exact same-ID replacement remains rejected by the permanent UUID
witness. Role UPDATE OR REPLACE collisions are rejected. Direct role deletion
is rejected while any user membership exists, and the canonical
`super_admin` role is never deletable or re-keyable by ordinary DML.
System-role tenant/slug and the `is_system` flag are immutable; unassigned
non-break-glass roles remain deletable. Quiesce role/permission writers for
migration cutover; PostgreSQL trigger ordering deliberately places the role
lifecycle check after the existing static parent-cascade fence.

Auth locks the issuer user first, then all issuer membership role rows
and the exact destination role ordered by ID, before reading grants.
The ledger stores the canonical destination ID and sorted role ID/epoch
pairs, not a global cache generation. No missing-target fallback at
acceptance. A missing built-in role is materialized at issuance using the
RBAC bootstrap owner; a concurrent creator's grants are not reconciled by
the loser. Failure rolls back that initialization too. A missing custom
role is rejected. A replacement role ID or any bound grant change denies
the old invite even if current grants again match. Existing target
roles and issuer roles are held until commit. Migration 000006 adds a
PostgreSQL BEFORE ROW guard for role_permissions: lock old/new role IDs
ordered by UUID FOR NO KEY UPDATE NOWAIT, then referenced permissions for
insert/update FOR SHARE NOWAIT. Tenant validation follows the guard;
the AFTER revision increment cannot wait for a new surviving role parent.
DELETE locks only the revision parent, allowing a same-transaction role
cascade. Active parent RLS fails closed. Late contention raises 55P03 and
requires a whole-transaction retry. The migration also protects artifact
grant/receipt INSERT/UPDATE FK parents in actor, role, exact definition
order using KEY SHARE NOWAIT. It does not change receipt semantics, cascade
policy, or revision values. The normal host path already owns these parents.
No complete multi-row or parent-cascade lock-order guarantee is claimed;
SQLite keeps its single-writer contract. PostgreSQL contention regressions
are authored but not executed.

This covers static role grants, not artifact-defined permissions (separate
authorization plane) or module-policy revisions. No wire change. Database
rollback, disabled triggers and trusted administrator bypasses are not
protected. Legacy unbound pending invites are revoked at cutover; accepted
receipts and prior revocations remain. Drain old binaries before migrations;
no live schema downgrade. Source regressions are authored, compilation and
PostgreSQL concurrency/upgrade/rollback tests remain unrun.

## RBAC control-plane credential transaction extension (2026-11-27)

The GraphQL role-definition owner invokes a mandatory host mutation authority
port before role writes. The host reuses Auth's direct-session fence and
locks tenant FK protection, actor, session, static composition/lifecycle
policy, and the union of actor memberships and exact target role ID ordered
by UUID. Both admitted and live management/grant ceilings apply. Retained
dormant grants use the locked availability, not a cached preflight. Recheck
the credential deadline before commit; missing provider fails closed.
The same port guards the REST artifact grant/revoke owner transaction,
including exact idempotent retries, and the owner locks the target role
against deletion. No new public GraphQL fields or REST payloads.

Trusted low-level owner calls do not claim bearer authentication. Artifact
definition/runtime entitlement, policy interactions beyond static module
authority, tenant activity and global cross-owner lock ordering still
require verification. Source regressions authored; compile and PostgreSQL
contention tests not run.

## Standalone replacement ordering extension (2026-11-27)

PostgreSQL standalone replacement takes the target user fence, then the
existing target membership, destination and SuperAdmin continuity roles in
canonical UUID order before per-role checks. Bootstrap assignment fences
the user and exact system role before touching shared permission vocabulary;
a late role conflict fails via NOWAIT. Lazy missing-role creation and bulk
repair remain outside a complete cross-owner ordering proof. PostgreSQL
regression evidence is authored but unrun.
The PostgreSQL regression covers both historical opposite lock orders.
Compilation and execution evidence are pending.

## Artifact catalog lock ordering extension (2026-11-27)

The separate artifact vocabulary owner orders admission by permission key and
normalized locale; projection orders persisted keys. PostgreSQL migration 000016
prevents late waits on the exact installation and translation FK parents and
on relation locks for existing grant/receipt parent guards. Canonical FK
constraints remain; metadata-only translation updates require no new parent.
55P03 requires whole-transaction retry. SQLite retains writer serialization.
This does not extend static role revision authority to artifact vocabulary or
prove global deadlock freedom. Source regression authored, unrun.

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

## Human request snapshot coverage after restore (2026-12-01)

Revision equality alone cannot establish that the restored relation graph
still covers a human request's admitted permissions. Final HTTP/WS admission
and scope-aware asynchronous checks observe revision and typed grants in one
RBAC owner statement. Require effective coverage of each admitted permission
rather than exact grant equality: module and OAuth filtering can narrow the
original set. A changed revision, missing subject, missing coverage or read
failure denies; the scope is not widened. No new schema or transport changes.
This does not identify a database incarnation, detect every equivalent-content
restore, or fence subsequent effects. Regression sources are unrun.

## Locked human credential verification continuity (2026-12-01)

The host shared human admin credential fence consumes the same admitted email
verification requirement as asynchronous request scope validation, checking
the locked actor before credential and role-dependent effects. Loss denies
and invalidates the matching request even when verification is optional for
new admission. Final HTTP/WS credential admission preserves the initially
observed verification as well. This does not change schema, lock order or
service OAuth semantics; it does not detect unobserved verification ABA or
extend a preflight into a universal commit fence. Source regression unrun.

## Revision-owner relation write mode (2026-12-01)

Migration `m20261201_000216_fence_static_revision_write_modes` strengthens the PostgreSQL BEFORE
relation guard for the revision owner from `ROW SHARE` to `ROW EXCLUSIVE
NOWAIT`, preserving read-only FK parent modes. The AFTER revision update
cannot then wait on a conflicting table lock upgrade after acquiring a
child row. Contention remains 55P03; retry the complete owner transaction.
Existing row order, triggers, deferred generation and SQLite are unchanged.
Quiesce relation writers for cutover. PostgreSQL source regression unrun.

## Artifact-bearing role delegation (2026-12-01)

Membership assignment also delegates the role's separate dynamic artifact grants.
The existing direct-session `modules:manage` control-plane rule therefore
applies to administrative user creation and role replacement for an
artifact-bearing destination, in addition to the static grant/hierarchy checks.
Both admitted and locked live ceilings must cover it; OAuth and grant-only
internal request snapshots cannot supply that direct-session authority.
The invitation ledger does not witness dynamic grants, so issuance and
acceptance reject artifact-bearing destinations even for a module administrator.
This deliberately leaves invitation delegation of dynamic grants unsupported
until an explicit durable artifact authority binding exists. Use ordinary
admin provisioning instead. Existing account bootstrap and trusted internal
membership writers keep their separate contracts.
The owner checks the exact tenant/destination while its role fence is held;
artifact relation changes share that fence. The restricted PostgreSQL read
requires READ COMMITTED, complete RLS visibility and a nonwaiting relation
lock; SQLite uses its existing writer serialization. No new schema or wire
contract. The change is not a full account-management or cross-owner lock-order
proof. Source regressions authored, unrun.

## Current artifact authority holder protection (2026-12-01)

Admin update and deletion must protect the target's existing dynamic grants,
not only a requested destination role. Changing credentials, status, profile
or memberships can control an artifact-bearing account without assigning a
new artifact grant. The common locked user-admin admission requires a direct
session with both admitted and live `modules:manage` for any administrative
update/deactivation of such an account (including self-targeting admin calls).
Existing hierarchy, static ceilings and credential checks still apply.
Self-service account lifecycle is not changed. RBAC checks all current tenant
memberships under the existing target user and UUID-ordered role union; both
platform and tenant artifact grants count, even if runtime-inactive. The shared
visibility guard rejects stale PostgreSQL transaction isolation, active RLS on
any participating table, and conflicting table locks without waiting. SQLite
uses the existing writer fence. No schema or wire change. Source regressions
cover the owner predicate; host runtime and PostgreSQL contention remain unrun.

## Current artifact runtime grant visibility (2026-12-01)

The runtime owner reads exact installation/scope/release permission keys on
its caller's credential and ordered role-fenced transaction. PostgreSQL
artifact grant changes do not advance static role revisions; acquiring the
role row cannot refresh a REPEATABLE READ or SERIALIZABLE snapshot. The
runtime grant read now requires READ COMMITTED, rejects active RLS on each
joined relation, and reserves all five ACCESS SHARE relation modes with
NOWAIT before observing grants. Conflicts and incomplete visibility deny the
operation; the caller must discard the transaction. SQLite retains writer
serialization. No new schema or transport field. This does not replace the
lease, composition, installation or security-epoch fences. An isolated
PostgreSQL regression models a revocation without a static revision advance
and a conflicting definition table lock; source authored, unrun.

### Late continuity and delegation lock admission

PostgreSQL standalone administrator continuity now reserves `users` and `user_roles` ACCESS SHARE NOWAIT and the exact canonical coordinator row FOR UPDATE NOWAIT before the existing no-op coordinator write. The late exact-role delegation helper reserves roles ROW SHARE and static grant/permission ACCESS SHARE NOWAIT before its FOR UPDATE NOWAIT lookup. This protects both row and table lock boundaries while retaining the ordered role-union admission and continuity write fence. A 55P03 remains a typed owner statement failure requiring whole-transaction rollback; do not retry an individual lock. SQLite and the durable generation contract are unchanged. This is a scoped lock-order improvement, not a global deadlock-freedom proof. PostgreSQL contention regression sources are unrun.

### Bulk repair and bootstrap lock phases

Bulk system-role repair now creates all missing roles (tenant UUID / role slug order), then prepares the union of missing permission keys in tenant/resource/action order, and only then seeds role links. Existing roles and concurrent winners remain untouched. Apply requires a real DatabaseTransaction, reserves PostgreSQL participating table modes NOWAIT and tenant FK parents KEY SHARE NOWAIT; SQLite reserves its writer before discovery. Bootstrap separately reserves exact role read/write and reconciliation table modes NOWAIT and checks late tenant FK parents without waiting. This closes the repair role-birth-after-vocabulary inversion and selected late bootstrap relation waits, not every possible concurrent unique-index wait. Roll back the complete owner transaction on failure. No new schema or global lock namespace; source regression tests are unrun.

### Exact static relation revision successors

Migration `m20261201_000241_verify_static_relation_revision_successors` replaces existing membership and grant relation revision writers in place. Each surviving affected user or role must persist exactly predecessor + 1; a transfer advances both distinct owners once, an exact no-op advances neither. Suppressed or rewritten updates abort the relation statement and its generation effects. A deleted cascade parent needs no revision. PostgreSQL retains the parent fences, checks complete visibility, and reserves the revision write mode and exact owner rows with NOWAIT. SQLite uses empty command views to verify the exact successor without persistent staging state. Global invalidation generation and role-identity-only revision logic remain separate and unchanged. Quiesce relation writers for cutover. This is not a DDL/restore boundary or proof of global lock ordering. SQLite and opt-in PostgreSQL regression sources are unrun.

### Exact role identity revision successor

Migration `m20261201_000242_verify_role_identity_revision_successor` binds each actual change of role tenant, slug or system flag to exactly OLD.grant_revision + 1. Identity mutation must not supply a separate revision change; presentation updates and exact identity replays do not advance it. PostgreSQL retains the same-row BEFORE guard, validates the final row and revision in an AFTER trigger, and rejects incomplete RLS visibility. SQLite reuses the 000241 revision-step command view for the checked nested write. Overflow, suppression of the nested update, or detected rewritten revision rolls back the identity change and associated generation effect. Direct monotonic revision-only maintenance remains separate. No extra durable counter, no new lock rank; quiesce role writers at cutover. This is not a DDL/restore boundary or proof of arbitrary custom-trigger ordering. SQLite and opt-in PostgreSQL regression sources are unrun.

## Direct SQL parent identity and role lifecycle (2026-12-01)

Ordinary DML must preserve the same role lifecycle invariants as the RBAC
control plane. The database now rejects deletion of any role with a surviving
user membership and permanently protects the canonical `super_admin` row.
System-role tenant/slug identity and every role's `is_system` flag are
immutable after creation; the canonical break-glass slug cannot be assigned
to a different role through UPDATE. Unassigned non-break-glass roles remain
deletable, including the seeded defaults.

Natural-key replacement of roles or permissions with a different UUID is
not an identity-preserving upsert. SQLite's REPLACE path is stopped before
it can delete the existing parent (even with recursive triggers disabled),
and PostgreSQL's BEFORE INSERT guard declines the replacement. Exact same-ID
replacement remains rejected by the permanent UUID witness. Role
UPDATE OR REPLACE collisions abort. Explicit deletion followed by a separate
insert is still possible where the role deletion contract permits it;
permission deletion continues to revoke linked grants through the existing
revision and generation triggers. The PostgreSQL role-delete guard runs after
the static parent-cascade fence so it observes the locked membership set.
SQLite and opt-in PostgreSQL regression sources are authored; execution is
pending.

## Sources of truth and ownership

RBAC owns the role epoch and exact role-permission relations. Auth and artifact operators
consume the epoch as authority evidence.

## Invariants

An actual grant identity change advances the affected role exactly once. Metadata-only updates
and exact repeats leave the epoch unchanged.

## Non-goals

This is static role grant history. Request-time availability and artifact installation authority
retain their owner checks.

## Data, transaction, and concurrency boundary

The permission mutation and exact epoch advancement share its transaction. The owner validates
the committed successor. Direct ordinary writes cannot publish an independent revision.

## Context dimensions

Bind tenant, role and exact grant identity. Human request authority also requires the captured
session and membership history.

## Events and projections

Existing invalidation generation remains the cache fence. Per-role epochs are durable inputs and
outlive cached grant views.

## Failure semantics

A mismatch, overflow or refused write aborts the relation mutation. Auth rejects a credential
bound to older grant evidence.

## Migration and cutover

Drain previous writers, apply the owner migration and deploy readers that require the new
witness before relying on it.

## Alternatives considered

A hash of current grants cannot distinguish remove-and-restore. A global cache generation does
not identify the affected role.

## Verification

Exercise exact add, remove, cascade and transfer on PostgreSQL and SQLite, stale human
snapshots, and blocked or suppressed successor writes.

## Consequences

Callers can distinguish grant history even after the visible permission set returns to the same
state.

## Editor grant snapshot

The coherent role overview and owner mutation result project an opaque string
from the exact role UUID and the existing static grant revision. An editor
supplies that snapshot on grant replacement. The owner checks it after
acquiring the existing role lock and before metadata or grant writes. A
mismatch returns a conflict without automatic rebase or retry. This uses the
existing revision, not an additional counter, and does not change module
policy or artifact grant revisions. The GraphQL owner requires the
precondition for every static grant replacement, including an empty list,
and rejects it on metadata-only edits. There is no unconditional GraphQL
replacement; native and browser transports use the same owner contract.

## Role deletion identity precondition

Deletion is a separate operation from grant replacement. The caller must pass
the confirmed role UUID and slug. The owner matches both in the routed tenant
and keeps the same target through live authority re-admission, locking, and
retry. A replacement at the same slug cannot satisfy an earlier confirmation.
The response returns the committed UUID and slug; admin transports require a
matching acknowledgement. Existing role lifecycle, membership, and artifact
cleanup rules are unchanged.

## Role update identity precondition

Every role update requires the selected UUID and slug, including changes
limited to the role name or description. The owner uses the same identity
check and locked tenant/UUID/slug binding as deletion. Grant replacement
still requires the exact static grant snapshot. This does not add a
presentation revision or change how concurrent edits to the same role's
presentation are resolved.

## Role assignment identity

The `assignUserRole` command requires the caller's selected tenant role UUID
alongside its slug. The host passes it into user administration and compares
it against the requested role in the existing UUID-ordered role lock set,
after live operator admission and before planning any effects. An explicitly
bound built-in destination is not lazily seeded. The same binding survives
transaction retries and both built-in and custom assignments. The owner
returns the confirmed UUID together with the user and slug. This does not
change the actor ceiling, grant scope, other Auth command contracts, or the
separate revision checks on role-definition edits.
