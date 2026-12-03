# Invalidated RBAC request snapshots fail closed

- Date: 2026-11-02
- Decision status: Accepted
- Implementation status: Implemented
- Owners: apps/server (request scope), rustok-rbac (persisted grants and policy)
- Extends: 2026-02-26-rbac-relation-source-of-truth-cutover
- Supersedes: None
- Superseded by: None

## Context

An authenticated request can carry permissions restricted by OAuth scopes. A
same-actor RBAC mutation invalidates the request snapshot, but falling back to
persisted grants can drop the token's narrower ceiling. The role snapshot can
also no longer be trusted. Permissions use implied `manage` semantics, so a
naive intersection of permission vectors is not a sound general solution.

## Decision

For a matching tenant and actor whose task-local request snapshot was invalidated,
the server's scope-aware permission decisions, permission listing and role lookup
must report unavailable authority, not use the old snapshot or fall back to
unscoped persisted grants. No matching snapshot (including another actor or tenant)
continues to use the existing persisted-grant behavior. Existing guards requiring
a valid snapshot continue to reject an invalidated one. In the server GraphQL
schema, a root-field admission hook rejects a new root resolver when the
matching authenticated task-local snapshot is invalid. Nested fields of a root
resolver already admitted are not rechecked by this hook. After a committed
grant edit the server's generation-aware role-writer clears the local cache and
conservatively expires the calling task's snapshot, including for an unrelated
role. Its retained legacy membership hook expires the calling snapshot before its
fallible lookup. The later
[grant-invalidation decision](2026-11-02-rbac-graphql-grant-invalidation.md)
records the durable generation and fan-out contract.

An authenticated request can be retried with fresh authentication context where
appropriate; callers must not blindly replay a mutation that may already have
committed. Returning unavailable is intentionally different from returning an
empty permission set or permission denied. Invalidation is terminal for that
snapshot; it is not refreshed or widened within the same task-local scope.

## Sources of truth and ownership

`rustok-rbac` owns persisted relation grants and policy. The server owns the
request-effective snapshot and its invalidation behavior. Token scopes and the
request's effective authority are ceilings, not new persisted grants.

## Invariants

### Allowed states

A valid matching snapshot can be used for request checks; no matching scope can
resolve persisted grants under the existing caller contract. A matching invalid
snapshot yields an error on the scope-aware fallback paths.

### Forbidden states

The server must not reinterpret an invalid matching snapshot as absence of a
scope and use unscoped persisted grants, return its stale role, or turn the
unavailable condition into a successful authorization decision.

## Authenticated credential deadline extension (2026-11-27)

A credential-bearing scope also becomes terminally invalid when its original
exclusive deadline is reached or the shared Auth application clock cannot
produce a healthy local observation. Permission, role and credential accessors,
matching-scope fallback guards, GraphQL root admission and captured artifact
scopes share that check. The grant-only trusted internal constructor retains
its existing contract. This is a process-local time check, not durable clock
corroboration or a new session/grant revocation fence. Source regressions are
unrun.

## Process-local epoch binding (2026-11-27)

Authentication samples the existing bounded cache epoch for the exact tenant
and actor before resolving database authority and checks it again before
returning the admitted user. The original token is carried into HTTP and WS
request scopes, including captured artifact scopes. A matching scope rejects
epoch drift or exhaustion, even when invalidation occurred before entering
the task-local scope. No refresh of the original token is allowed. WebSocket
lease admission and local output checks also reject drift.

Targeted cache invalidation advances one of the existing 64 bounded stripes;
a collision conservatively expires unrelated authenticated scopes on that
stripe. A full clear advances the global epoch. Trusted grant-only scopes
retain their task-local contract. Cross-task observation requires no new
cache, subscription, allocation per actor or persistent generation. This
also observes remote invalidations after local delivery, not at remote
commit. Source regressions are unrun.

## Durable static authority at asynchronous admission (2026-11-27)

Retain the exact single-statement owner membership/role-grant revision
observed during JWT admission in CurrentUser and the authenticated scope.
Scope-aware service decisions, permission/role listing, the request policy
resolver and GraphQL root admission re-read that revision before consuming the
original ceiling. A mismatch, missing evidence or failed read invalidates the
shared scope; the local deadline and epoch are checked again after the read.
WebSocket revalidation compares the original revision even if the effective
permissions and role return to their original values. No new grants are loaded
into the request ceiling, no locks or migrations are introduced.

This closes direct static relation ABA at those asynchronous boundaries without
depending on Redis delivery. It costs one owner read per successful static
scope check. Service OAuth has no static membership revision; credential,
module availability, sync-only snapshot consumers, nested GraphQL fields and
already admitted effects require their respective authority contracts. An
ordinary read is not a commit-time fence. Source regressions are unrun.

## Fallible snapshot lookup and REST permission admission (2026-11-27)

Service and request-policy fallback consumers use a fallible snapshot lookup:
only actual absence or a different tenant/actor permits persisted fallback.
Matching invalidation remains an unavailable error even if it occurs while
cloning the original snapshot. The synchronous REST permission helper and
its extractor macro verify the CurrentUser's original exclusive deadline
and process-local epoch; a matching scope must also authorize each effective
permission. This preserves wildcard semantics without widening either
ceiling. Unavailable evidence is distinct from normal permission denial.
These synchronous checks perform no durable read or later effect fence.
Source regressions are unrun.

## GraphQL executor context binding (2026-11-27)

HTTP and WS controllers attach the original RbacRequestScope to executor
data. The security extension treats that marker as mandatory evidence:
task-local scope must equal the original scope, and AuthContext must not
exceed its effective permission ceiling. Credential-bearing markers also
bind the session, principal kind, OAuth client and token scopes. Missing or
substituted scope is unavailable; trusted unmarked schema calls retain their
existing contract. Root admission checks the binding before and after its
durable revision observation. Nested query fields check local validity,
including binding, without a database observation per scalar. Only the
selected mutation retains the nested receipt serialization exception.
Fresh protected reads within a mutation payload and durable revocation
during nested queries still require owner-specific checks. Source regressions
are unrun.

## Fresh nested reads versus command receipts (2026-11-27)

The shared GraphQL read authority handle is host-composed and fail closed:
missing provider, missing admission marker, wrong tenant, invalid scope or
durable static revision drift prevents a fresh protected read. Explicit
consumers check before reading and again before releasing the result. The
host reuses the original scope binding and durable static reader, not
unscoped persisted grants. This is an observation boundary, not a
transaction fence or continuous credential/module policy authority.

Blog moderation queue reads require effective Comments moderate AND list
grants (manage implies both), retain the actual actor and permission ceiling
instead of System, and recheck Blog module availability. User live role,
can, tenant name and custom fields reads require current authority.
The owner mutation record already carries role and tenant name; these two
receipt fields are serialized directly without a new read. A denied fresh
non-null field can still propagate a GraphQL null after commit. Other
receipt projections and protected nested consumers remain open. No schema
field type change. Source regressions authored, unrun.

## Durable request credential observations (2026-11-27)

Matching credential-bearing scopes now revalidate the admitted identity
against live tenant, human account, recovery revision and session (including
the absolute deadline), or OAuth app, grant, exact access registration,
scopes and consent lineage. Initial and subsequent OAuth access checks
share the same registration storage predicate; the scope retains only the
admitted digest, never the bearer token. Service principals also verify
that current app grants restricted by the original scopes still cover
every admitted permission; human principals retain the static revision
check. Loss of verification already observed at admission denies. Missing
storage/evidence or a failed observation terminally invalidates that scope,
including captured clones. Existing grant-only trusted scopes are unchanged.

These are observations at async service, GraphQL root and explicit fresh
read boundaries, not a single atomic credential/permission snapshot or
transaction fence. The guarded local clock is used at each check; no new
durable clock write is performed there. JWT key/witness revocation, newly
enabled verification requirements, continuous module policy and unscoped or
synchronous-only consumers require separate runtime authority integration.
A revocation restored before any observation is not necessarily detected.
Source regressions authored, unrun.

## Non-goals

This change does not create an atomic revocation fence, ensure immediate
cross-replica invalidation, propagate task-locals to spawned tasks, or make all
consumers of immutable `AuthContext` snapshots react to local invalidation. The
GraphQL hook cannot revoke a field already admitted; nested mutation payloads
retain the receipt exception. Absent task-local scope is invalid for a marked
HTTP/WS admission, not for trusted unmarked schema calls. Those other paths need
separate review and changes before claiming request-wide revocation or universal
ceiling enforcement. Authentication and explicit
transaction-bound authoritative reads retain their existing distinct contracts.

## Data, transaction, and concurrency boundary

No persistence or migration changes. The direct task-local invalidation helpers
retain exact tenant/actor or full-scope semantics; runtime cache invalidation
also advances the shared epoch as described above. This is not an atomic guard
over future commits or responses.

## Context dimensions

Tenant and actor identity select the snapshot. OAuth scopes restrict the initial
permissions. Channel, locale and trace fields do not change this lookup.

## Events and projections

No events are added. Existing invalidation events and durable generation retain
their contracts. Other authenticated tasks observe the process-local epoch at subsequent
scope checks. Replicas depend on existing event delivery and durable recovery.

## Failure semantics

A matching invalid scope yields the server's generic internal/unavailable error;
no stale or widened authorization decision is produced on these service paths.
The mutation triggering invalidation may already have committed.

## Migration and cutover

No stored data changes. Callers must tolerate an error on later matching checks
within an invalidated scope. Outside that scope, behavior is unchanged.

## Alternatives considered

- Re-resolve full persisted grants: rejected because it loses token restrictions.
- Intersect vectors: rejected without a canonical effective-permission and role
  ceiling model, since `manage` implies other actions.
- Return empty grants: rejected because unavailability is not a normal denial.
- Keep using the old snapshot: rejected because grants or roles may be revoked.

## Verification

Test valid, absent, mismatched and invalidated scopes, including single/any/all,
permission-list and role lookups, the owner-policy adapter, self-invalidation,
GraphQL root-field sequencing and post-commit membership-lookup failure, and
safe error mapping. Run server tests with the workspace toolchain and real
transport/database integration; local task-scope tests are not evidence of
cross-replica or transaction-spanning revocation.

## Consequences

Within an invalidated task-local scope, further scope-aware checks for that actor
fail. A new authenticated scope may be established at an appropriate boundary.
This availability tradeoff prevents the targeted same-task ceiling fallback;
other snapshot consumers remain an open security boundary.

## Continuous static module-policy observation (2026-11-27)

JWT admission retains the tenant-bound effective-policy content identity,
composition revision and availability used to filter the original grants.
The final admission compares that evidence with the independently resolved
current owner policy. Authenticated scope-aware async checks re-observe the
same evidence through the uncached Modules owner, after live credential and
static RBAC observations. A difference (even if the grant set is unchanged),
missing composition or read failure terminally invalidates the scope and its
captured clones; it never refreshes the original ceiling. WebSocket admission
compares the same evidence through the existing scope equality. Uncomposed
hosts and trusted grant-only scopes retain their existing contracts.

The recheck does not initialize missing composition, take writer fences or
introduce new migrations. This is an optimistic observation, not an atomic
revocation/effect fence. The effective-policy digest may repeat after a
lifecycle ABA; the durable tenant lifecycle sequence and raw-DML continuity
are separate work. Sync-only and unscoped consumers are not covered. Source
regression covers policy drift without a notification and terminal invalidation
after restoration; compilation and execution remain pending.

Existing WebSocket lease revalidation uses the same JWT admission resolver in
non-initializing mode. Only fresh credential admission retains the bootstrap
path. A missing active composition cannot be recreated by a lease recheck.

### Durable lifecycle cursor in request module authority (2026-11-27)

The host retains the Modules owner's exact optional `module.lifecycle`
cursor state (digest and monotonic sequence), plus the active composition
revision and verified manifest hash. An uncached policy observation brackets
its evaluation with composition and cursor reads; drift or unreadable evidence
fails closed. The read-only cursor port sets transaction-local tenant scope,
never inserts a cursor or locks a writer row, and distinguishes missing from
issued zero state. The original authenticated scope, including WebSocket lease
and captured clones, compares the complete owner observation. A canonical
lifecycle transition/resync ABA is detected even if the final policy digest and
grants equal those admitted earlier. Conservative invalidation is intentional
for unrelated tenant lifecycle transitions and first cursor creation.

This is not a transaction-spanning revocation fence. Raw SQL bypass of owner
transition writers or deletion/recreation of owner generations is not covered
by the sequence contract; database-level enforcement and PostgreSQL contention
verification remain open. SQLite source regressions cover read-only absence,
rollback and cursor ABA without notification; execution is pending.

PostgreSQL source regression `lifecycle_cursor_observation_is_read_only_and_detects_committed_aba` uses independent pools and an uncommitted writer row lock. It asserts that the reader observes the previous committed state without blocking, rollback preserves the admitted state, a committed digest ABA advances the sequence, and another tenant remains isolated. The ignored integration test is authored but unrun.

### Static intent physical change witness (2026-11-27)

Migration `m20261127_000105_static_intent_authority_generation` installs a permanent per-tenant generation maintained transactionally by `tenant_modules` DML triggers. It complements, rather than changes, the lifecycle event cursor: INSERT/DELETE and changed enablement advance the witness; settings-only updates do not. SQLite additionally advances on override ID changes and rejects cross-tenant implicit REPLACE, including rowid conflicts. PostgreSQL forbids TRUNCATE of intent or witness history; both backends reject witness reset, deletion, identity replacement and overflow. Zero is the cutover baseline, not reconstructed history. No tenant FK removes witness history on deletion. RBAC uncached observations bracket policy evaluation with this owner-issued generation in addition to the lifecycle cursor and composition identity. A completed raw-DML ABA invalidates admitted scope and WebSocket leases, without event delivery. The witness is not a policy engine or event producer. DDL/privileged trigger bypass, database restore, composition raw-DML ABA and commit-time authorization fences remain distinct boundaries. Deployment must apply migrations before the new auth reader. Regression sources authored, not executed.

PostgreSQL integration regression `static_intent_generation_observes_committed_sql_aba_and_rejects_history_reset` covers the registered migration, two independent pools, settings-only updates, reader visibility during an uncommitted write, rollback, committed direct-SQL ABA, tenant isolation and history reset/TRUNCATE denial. It is authored and ignored pending maintainer execution. The deployed application-role RLS/privilege matrix also requires verification; migrations run before auth reader cutover.

## HTTP GraphQL original admission binding (2026-12-01)

HTTP GraphQL consumes the original credential-bearing middleware admission
marker together with its AuthContext and explicit principal kind. The
marker must match the valid task-local state and exact original permission
snapshot before GraphQL implication expansion. Do not resolve the bearer
again or create a fresh task-local state: doing so can replace the original
ceiling and lose terminal invalidation. Authenticated requests without the
complete middleware evidence fail closed, and anonymous execution masks an
outer scope. Standalone authenticated HTTP GraphQL composition requires the
canonical auth middleware. Existing WS revalidation and durable root
checks remain unchanged. Source regressions are unrun.

## REST CurrentUser original admission (2026-12-01)

Ordinary HTTP middleware publishes the admitted user snapshot and the
original authorization header digest/tenant context alongside AuthContext,
principal and RBAC evidence. REST extractors bind these to the original
valid task-local state, recheck signing/clock and durable scope authority,
and return the original user rather than refresh its grants. Missing or
substituted evidence fails closed. Anonymous admission cannot be upgraded
inside the request. Independent standalone extraction without middleware
markers and protocol-owned endpoints retain their earlier contract. This
is not a transaction fence; profile fields are admission-time data.
Source regressions are unrun.

## Native server-function HTTP admission (2026-12-01)

The canonical host native dispatcher reuses REST original-admission
validation before invoking module server functions that can read AuthContext
from Leptos request parts. It requires explicit anonymous or authenticated
middleware evidence, rejects partial context, and never replaces an admitted
RBAC scope with a fresh one. Anonymous dispatch explicitly masks outer
scope. This is a pre-dispatch observation, not a transaction fence, and does
not change independent module routes or document SSR. Source regressions
are unrun.

## Connection-owned WebSocket RBAC validity (2026-12-01)

Create one shared validity state when the connection publishes its admitted
snapshot. Polling the GraphQL stream re-enters this exact state, rather than
constructing another from equal immutable evidence. Terminal invalidation
survives cancelled polls and later successful durable observations; revalidation
and local output checks reject it. Failed revalidation invalidates the state.
The state is connection-wide and its owner revokes captured callbacks on drop.
Pre-init polls mask outer scope. This does not propagate task-locals through
arbitrary detached tasks or revoke an already committed effect. Regression
sources are unrun.

## Request-owned lifetime for captured RBAC authority (2026-12-01)

The ordinary task-local admission wrapper owns a non-cloneable RAII guard
for handler execution. Returning, cancellation or unwind invalidates the
shared state even if an isolated artifact callback still holds an Arc.
Nested masking and independent nested admission preserve the outer owner.
WebSocket owns the same guard for the connection and revokes before final
transport cleanup, not between polls. Captures cannot extend the owner
lifetime. No implicit task-local inheritance, streaming-body authority,
transaction rollback or durable-job authorization is introduced. Source
regressions are unrun.

## Auth admin transaction settlement (2026-12-01)

User/invite and OAuth admin writes require original credential binding and
terminal task-local validity before and after the final transaction-local
clock/signing observation, including idempotent invite settlement. Operator
settlement uses the same helper. No extra SQL locks, independent checkout,
or retry of uncertain commits is introduced. Existing durable owner locks
remain the transaction authority. A failure before commit leaves writes
uncommitted, including the transactional event. This is a last application
checkpoint, not atomic synchronization with invalidation after COMMIT is
submitted. Regression injects invalidation from a successful event callback;
source is unrun.
