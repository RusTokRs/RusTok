# Durable invalidation for GraphQL role-grant edits

- Date: 2026-11-02
- Decision status: Accepted
- Implementation status: Implemented
- Owners: rustok-rbac (grant write and generation), apps/server (cache integration)
- Extends: 2026-02-26-rbac-relation-source-of-truth-cutover
- Supersedes: None
- Superseded by: None

## Context

The owner GraphQL `update_role` rewrites persisted role-permission grants, but
previously committed without advancing the durable permission invalidation
generation. A best-effort post-commit membership lookup could fail or be
cancelled, leaving caches in this or other replicas unaware of the grant edit.
The generation watchdog cannot recover a change that never advanced the marker.

## Decision

When `update_role` receives a permissions replacement, reserve one durable RBAC
permission generation in the same transaction as the role and grant writes.
Reservation failure aborts the transaction; an omitted permissions field does not
reserve a generation. A supplied but identical set may still be rewritten and
therefore conservatively advances the marker. No new schema is required.

After commit the owner offers the committed generation to a host callback. The
server clears its local permission cache and attempts an all-users invalidation
publication using that generation. Publication is a latency optimization, not the
authoritative record: existing generation watchers reconcile a missed signal.
Contiguous delivery alone does not authorize checkpoint advancement: the
listener corroborates the current database marker and shared process
predecessor. Even on agreement, the scalar marker cannot bind the event key
to the committed mutation: a delayed pre-restore notification can reuse a
generation for a different subject. The listener validates the key and clears
the entire namespace before acknowledging that global checkpoint. On disagreement
it clears through the database observation, never acknowledging a future event
offset. The originating writer may still invalidate its known local target.
This deliberately trades remote cache locality for correct checkpoint coverage,
without new schema or transport changes. A restore that reproduces an already
acknowledged generation without an observable transition still requires
coordinated recovery; this is not a database-incarnation witness. Source
regressions unrun.
Host callback failure must not change a successful committed mutation into an
error that implies rollback. A caller still needs idempotency-aware recovery if
execution is cancelled or the response is lost after commit.

## Sources of truth and ownership

`rustok-rbac` owns persisted role grants and the durable generation reservation.
The server owns process-local cache clearing, best-effort fan-out and watchdogs.
The generation is a recovery watermark, not a per-role event or authorization
snapshot. Other hosts must ensure their cache observes the durable generation or
implement equivalent invalidation; the callback has a compatibility default that
delegates to the older membership invalidation hook.

## Invariants

### Allowed states

A committed permissions replacement has a committed generation in the same
transaction. A metadata-only edit need not advance it. Any fast invalidation can
be lost without losing the database watermark.

### Forbidden states

A grant replacement must not commit after generation reservation fails, or use
an uncommitted generation for post-commit notification. A failed notification
must not be presented as though the prior database mutation rolled back.

## Non-goals

This does not implement a durable outbox event, synchronous fleet-wide
revocation, transaction-spanning authorization fencing, coherent concurrent
role-edit validation, or replay-safe mutation receipts. Existing task-local
scope and in-flight snapshot limitations remain. Watchdog recovery depends on
running and healthy readers, not a fixed latency guarantee.

## Data, transaction, and concurrency boundary

The role write, grant replacement, and generation reservation share the owner
transaction. The generation row serializes reservations. On the inspected
role-edit, user-admin, committed role replacement and artifact-assignment
paths it is a late write fence, after tenant/credential/user/role and
grant/receipt identities; subsequent outbox or deadline checks must not
acquire a new earlier-ranked identity. PostgreSQL reserves ROW EXCLUSIVE table
and FOR UPDATE singleton fences with NOWAIT, consistent with the artifact grant
trigger, so a late reservation cannot wait on either lock. Explicit reservation
also rejects active RLS on the singleton after reserving the table mode,
including a policy that permits the current row; a partial view is not global
generation authority. Contention fails the
owner transaction; any retry must start with fresh authorization and must not
replay an uncertain commit. The owner reservation preserves the driver DbErr
through the host write adapter; the standalone committed replacement uses the
shared rollback-only retry contract. Request-bound administration still needs
fresh credential admission before it can safely retry. The user deactivation
host path now retries typed reservation conflicts before event publication,
repeating the original ceiling and locked live authority checks. Other admin
paths are not uniformly covered. Admin update now also retries typed generation
reservation conflicts, keeping its original metadata conflict baseline and
recomputing locked plans. Admin create retries typed insertion/assignment
failures only, before publication. GraphQL role create/update/delete now retain
owner statement DbErr until rollback/retry admission, re-enter host authority on
each attempt, and pin existing target UUID and slug. Host authority failures
and commit errors are not automatically retried; notify only after commit.
Role creation uniqueness uses the typed constraint classification rather than
formatted text. Reserve by UPDATE RETURNING, reject
invalid or exhausted integer storage without mutating it, and publish only
the assigned committed generation. Do not use this global watermark as a
per-role authorization fence. The seeded singleton is permanent under ordinary
SQL DML; updates must strictly increase its integer generation. Explicit
forward-only recovery may skip values; ordinary reservation advances by one.
Explicit owner reservation observes the predecessor under the existing PostgreSQL NOWAIT singleton lock (SQLite reserves the writer before the read). It verifies both the returned and persisted generation equal exactly predecessor + 1 before exposing the marker. A rewritten or suppressed successor is a failed reservation: roll back the entire owner transaction, never publish or retry the reservation alone. Deliberate forward-only recovery and deferred relation-owned generation triggers retain their separate contracts. SQLite and opt-in PostgreSQL regression sources are unrun.
Corrupt or missing predecessor storage requires offline recovery. Privileged
DDL and restoration remain separate boundaries. Single-role grant materialization uses the
same ordered (resource, action) vocabulary keys in control-plane, bootstrap
and repair writers. This is not a complete multi-role/bulk lock-order proof.
Post-commit local
clearing and optional fan-out occur outside it; process crashes can occur before
those actions, leaving the durable generation for eventual reconciliation.

## Context dimensions

The role edit is tenant-scoped. The generation and all-users invalidation are
global to the RBAC permission-cache namespace. Actor, channel, locale and trace
context do not form separate generation counters.

## Events and projections

No new domain event or transactional outbox row is created. The best-effort cache
message carries the committed generation, while the database marker is the
recovery source for watchers. In-flight request and WebSocket snapshots are not
synchronously revoked by a cache clear.

## Failure semantics

Reservation/storage failure returns a sanitized error before commit and rolls
back writes. Fast-path failure after commit is logged and is not reclassified as
an uncommitted mutation; the generation remains available to watchers. A broken
or stalled watchdog can delay recovery without an upper bound.

## Migration and cutover

The existing `rbac_invalidation_state` migration must be installed before grant
edits. Hosts may override the new generation-aware callback; the default
continues to call the existing membership hook for source compatibility. Clients
see no new field, but unavailable generation storage now rejects grant edits.

## Alternatives considered

- Membership-only invalidation: rejected because lookup, process or fan-out can fail.
- Report an error after commit: rejected because it can misrepresent committed work.
- Rely on cache TTL: rejected because it is not a durable recovery signal and
  does not bound already-created request snapshots.
- Transactional outbox: desirable for richer durable events, but not necessary
  for the existing global-generation reconciliation and not implemented here.

## Verification

Test generation commit and rollback together with role/grant writes, absent or
exhausted generation state, metadata-only updates, generation-aware callback,
legacy callback fallback and callback failure after commit. Exercise real
multi-replica watchers and concurrent PostgreSQL role edits before rollout; unit
and source tests alone do not prove distributed delivery or a revocation fence.

## Consequences

Grant-edit operations now depend on generation storage and can cause global cache
clears. Recovery is durable but eventual, with no promise of immediate denial
for already admitted operations or snapshots.

## Artifact grant database coupling extension (2026-11-27)

Migration 000017 makes the existing artifact grant relation itself responsible
for advancing the same recovery watermark on actual row births, removals and
authority-tuple changes. PostgreSQL advances through deferred constraint
triggers at commit by default and refuses a contended watermark without
waiting; PostgreSQL also rejects active row-level security on the global
watermark and a zero-row UPDATE. SQLite advances inside the serialized write;
both artifact and static triggers abort the domain statement if the watermark
UPDATE does not affect exactly one row. Raw grant DELETE and
changed identity require nonwaiting affected-role fences. The artifact owner
no longer separately reserves a generation; its receipt and event share the
transaction, including a commit-time failure. Direct SQL does not synthesize
owner events. This is per changed row, not a new counter or universal
once-per-transaction protocol. Exact state no-ops and replays advance nothing.
Drain old writers and advance once at cutover to invalidate old continuity
receipts. Direct static relation generation coupling and general safe retry
remain open; source regressions authored, unrun.

## Artifact operation receipt lock-order refinement

Owner assignment on PostgreSQL uses nonwaiting definition relation/row and
receipt relation admission, followed by a transaction-scoped try-advisory
fence keyed by tenant and idempotency key before reading or inserting the
receipt. This avoids owner-to-owner unique-index waits under different role
locks. A busy key rejects the transaction without reporting an idempotency
payload mismatch. The owner and HTTP transaction adapters explicitly roll back
on pre-commit errors. The unique constraint remains authoritative; raw receipt
DML that bypasses this advisory fence and receipt retention are separate gaps.
No uncertain commit is replayed. Regression sources are unrun.

## Artifact operation witness retention

A separate permanent key witness, with no FK to the deletable detailed receipt,
consumes each tenant/idempotency-key on actual receipt insertion in the same
transaction. Historical receipts are backfilled; history deleted before cutover
is unavailable. Detailed receipt updates are forbidden; cleanup may delete them
but cannot release the key. Retired keys fail closed (HTTP 409), rather than
reapply an old grant. PostgreSQL guards raw receipt writers with the existing
try-advisory namespace; SQLite explicitly rejects conflict-algorithm bypasses.
The witness is not a full response receipt and is not a commit-recovery API.
It retains exact keys permanently; keys must not contain secrets. Drain old
writers before applying the additive migration, which cannot be downgraded
safely. Privileged DDL/restore is outside ordinary DML guarantees.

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
marker. Status-only updates still reserve explicitly. GraphQL grant
replacement now uses relation-owned generation (see extension below); repair
notification markers remain conservative additional advances pending migration. Generation is a recovery watermark, not
an operation counter; gaps require namespace-wide reconciliation. Drain old
writers before applying. No uncertain commit retry. Source tests unrun.

SQLite additionally guards hidden rowid changes and insert collisions on static
relation tables. With recursive triggers disabled, REPLACE could otherwise
remove a different authority owner's relation without its DELETE-trigger history.
The guard rejects all rowid aliases and uses explicit ABORT; normal UUID-keyed
writes remain unchanged. Migration m20261127_000208_fence_static_relation_rowids is forward-only; source regression
unrun.

## GraphQL grant replacement uses relation-owned generation (2026-12-01)

The earlier explicit GraphQL reservation is superseded for actual grant-link
changes. A supplied replacement deletes existing links and inserts its
validated deduplicated set; the writer checks the exact deletion count and
each insert effect. PostgreSQL flushes only the named deferred static
constraints at the SQL-only tail; SQLite has already advanced on row changes.
The post-commit callback carries that transaction's resulting watermark, not
an intermediate explicit reservation. Identical nonempty replacements still
rewrite links, advancing per changed row. An empty-to-empty supplied set
retains one explicit marker under the prior notification contract. Metadata-only
edits reserve none. The migration-backed SQLite and opt-in PostgreSQL GraphQL
fixtures now exercise the actual owner generation coupling, including retry
rollback, exact callback observation, empty replacement and suppressed writes.
No schema change; static coupling migration 000207 is a prerequisite. Repair
notification markers and outbox-tail lock ordering remain separate work.
Source regressions unrun.

## Exact grant replacement replay (2026-12-01)

Supersedes the identical-set rewrite and empty-to-empty explicit marker
contract above. After locked current-grant reads and both actor ceilings
plus dormant-grant validation, compare canonical keys without deduplicating
persisted rows. A complete exact set is a grant no-op (including the empty
set). No relation DML, grant revision advance, generation reservation or
generation callback is needed. A malformed, orphan or cross-tenant relation
must not disappear from the comparison. Actual differences retain the
existing checked replacement and trigger-owned generation path.
Metadata changes remain independently writable. This is state idempotency,
not a mutation receipt or protection against a replay after an intervening
different edit. Regression sources authored; execution pending.

## Artifact grant generation before Outbox (2026-12-01)

The canonical artifact assignment owner flushes only its two named deferred
PostgreSQL generation constraints after actual grant DML and before invoking
the transactional publisher. The constraints are restored to deferred timing;
raw DML keeps its existing default. SQLite has already advanced on row DML.
No extra reservation, generation receipt field or schema change is introduced.
The publisher is a terminal transactional port, not a new domain lock boundary.
Generation contention now fails before publication, and rollback discards the
grant, receipt and any queued generation increment. Uncertain commits are not
retried; callers must retain their existing idempotency key. This is not a
proof of complete cross-owner lock order, nor does it introduce automatic
artifact assignment retries. PostgreSQL regression source authored, unrun.

## Scoped artifact projection admission (2026-12-01)

Scoped projection now enters the same per-release admission gate before
observing the seal and creating the installation identity. PostgreSQL uses
READ COMMITTED regardless of the connection default. Admission and projection
reserve the participating localization and scoped relation modes with NOWAIT
before their writes and reject incomplete RLS visibility, including empty
vocabularies. SQLite enters the same writer reservation before reading.
Canonical localization replay and projection of the same release serialize;
contention fails the whole operation rather than waiting on a late relation
lock. No schema or permission grant changes. Direct SQL metadata writers and
arbitrary scoped definition DML are not certified by this gate. A continuity
preview is still not transfer authority: actual grant carry/reconciliation
and guarded rollback remain unwired. Regression sources authored, unrun.

## Artifact grant state confirmation (2026-12-01)

Before a new assignment receipt is reserved, the owner observes the exact
role/definition grant under the existing identity fences. PostgreSQL reserves
ROW EXCLUSIVE NOWAIT on the grant table and requires READ COMMITTED without
active RLS; standalone assignment explicitly starts READ COMMITTED. A true
no-op records confirmation without grant DML. A real change must affect one
row and the exact requested state must be observed before generation flush
and event publication. Suppressed INSERT/DELETE is not confirmation; failure
requires whole-transaction rollback including the receipt and its permanent
operation-key witness. Exact completed replay still returns the original
receipt without reapplying a grant. No schema or wire changes. This is a
prerequisite for trustworthy grant carry, not the stable scope-grant model or
an activation/rollback transfer implementation. SQLite regression source
covers suppressed changes and successful reuse of the unconsumed key; unrun.

### Exact relation-owned generation successor

Migration `m20261201_000233_verify_relation_generation_successor` replaces the existing static and artifact generation trigger implementations in place, including upgraded databases. PostgreSQL retains the deferred trigger identities, complete visibility and late table/row NOWAIT fences, and compares the locked predecessor, UPDATE RETURNING, and persisted successor. SQLite uses an empty command view with an INSTEAD OF INSERT trigger to carry the expected successor through the update and readback without another counter or persistent staging row. Every actual relation effect must advance exactly one; suppression, corruption, exhaustion or rewritten storage aborts the relation statement (PostgreSQL: deferred flush/commit). Exact no-ops remain unchanged. Deliberate direct forward-only recovery of the watermark remains separate; the view cannot assign an arbitrary generation. This does not constitute a privilege boundary against DDL or a database restore. SQLite and opt-in PostgreSQL regression sources are unrun.

### Artifact operation receipt and witness admission

Artifact assignment reserves PostgreSQL actor/role relation modes and exact parent rows with NOWAIT before definition/operation admission. Receipt creation and replay require READ COMMITTED and complete receipt/witness visibility, reserving the witness write mode before lookup. The owner checks the exact persisted operation UUID and command plus permanent witness before grant DML or event publication. A receipt lacking its witness cannot acknowledge a retry; suppressed or contradictory persistence aborts the owner transaction. Retired keys remain non-reusable; exact completed retries remain silent. This is an owner-boundary check, not protection against privileged DDL or a full cross-owner lock-order proof. SQLite regression source authored; tests unrun.

### Catalog preview visibility and translation readback

Artifact continuity preview reserves release vocabulary read modes before the RBAC watermark ACCESS SHARE NOWAIT and rejects active PostgreSQL RLS on the watermark. It retains a single REPEATABLE READ snapshot and does not advance or lock the generation row for write; commit revalidation remains a separate late write fence. Release admission and scoped projection now verify each requested translation's persisted label and description under the owner transaction after its upsert, rejecting a rewritten or missing copy before success. Existing localization replay/merge semantics are unchanged. SQLite rollback and opt-in PostgreSQL relation contention regression sources are unrun. The Modules security epoch is a separate owner authority; this change does not establish a global cross-owner ordering proof.
