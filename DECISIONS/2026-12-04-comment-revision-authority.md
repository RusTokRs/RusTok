# Durable Comment Revision Authority

- Date: 2026-12-04
- Decision status: Accepted
- Amended: 2026-12-11
- Implementation status: In progress
- Owners: rustok-comments / rustok-blog
- Extends: [Comments-to-Blog reply count projection](./2026-07-16-comments-blog-event-projection.md)
- Supersedes: [Comments-to-Blog Monotonic Snapshot Cursor](./2026-09-22-comments-blog-monotonic-snapshot-cursor.md)
- Superseded by: None

## Context

The earlier snapshot cursor correctly distinguished a Blog post's processed-state
generation from envelope identity, but treated ULID order as comment causality.
Random suffixes and clock skew make that assumption false. A body-only event also
does not contain enough information to determine current public visibility.
Adding a second complete-state event would duplicate data that the Comments
owner port can already provide and require a wire-schema/digest cutover.

## Decision

Comments owns a positive, durable per-comment revision on its comment row.
Create initializes it to 1; each committed body change, moderation transition
or soft deletion advances it exactly once under the owner mutation lock.
Identical body/status requests are no-ops only after applicable preconditions
are satisfied. Comments publishes the observed owner revision with moderation
queue items. Blog echoes this value as an exact command precondition, not as a
cross-module causal frontier. Read status, revision and localized body within
one owner database snapshot. For every reviewed status, body update or delete
command, compare its positive expected revision with the current revision after
acquiring the thread and live comment locks, before any mutation or no-op admission.
The trusted system-only compensation for an already created comment whose Blog
target policy disappeared is not a reviewed decision and retains its original
revision-independent delete receipt identity. A user or delegated user cannot
omit the expected revision. A mismatch is a typed conflict and makes no
state/event change. The expected revision participates in receipt identity;
terminal exact replay observes the existing receipt without re-executing CAS.
Only a confirmed failed moderation receipt exposes the terminal
`comments.moderation_stale_revision` code for revision conflicts; other
confirmed domain failures use `comments.moderation_rejected`. Attempt-local
conflicts and authorization failures are not terminal receipt evidence.
Browser-facing GraphQL transports use a decimal string to preserve BIGINT
precision. The standalone Comments admin uses the selected durable owner port with the same
required precondition. Legacy successful receipts may omit revision; live reads always
provide it.

Thread open/close has an independent positive `comment_threads.status_revision`.
Creation initializes it to 1; only a real thread status transition advances it.
Counter/position maintenance does not invalidate a reviewed status decision.
Both current owner selectors compare the expected status revision under the
tenant-qualified writer fence, before even a no-op. The native admin echoes the
reviewed thread revision. The owner port now supports exact durable replay bound to the authenticated actor and reviewed thread ID; the status transition and receipt completion commit together. Remote user commands use signed delegation. Native admin dispatch and retained retry now use the selected port and the same per-principal IndexedDB journal as comment moderation. Blog and Comments moderation use atomic browser compare/exchange, preserving exact prior command identities and rejecting different predecessors; browser storage is a recovery aid, not the authority for mutation or receipt identity. Stop old status writers before the forward migration.

Existing CommentCreated, CommentUpdated, CommentStatusChanged and CommentDeleted
events are invalidation signals for Blog's derived public count, not visibility
facts. For each delivery Blog reads the current approved, non-deleted total
through CommentsThreadPort and writes that absolute count. It does not derive
visibility from event payloads, timestamps, delivery order or ULIDs. No second
state event, Outbox or transport is introduced.

The owner read uses a bounded port deadline and runs outside a Blog database
transaction. Blog captures the current per-post projection revision, reads
Comments, then starts a short transaction, locks the post and compares the
revision again. If another projection committed while the owner read was in
flight, Blog rolls back and retries with a fresh owner read. This prevents an
older concurrent read from overwriting a newer completed projection and avoids
holding a pooled Blog database connection across a port call.

The existing lifecycle events continue to use the canonical host-selected
Events transactional writer (`rustok_core::events::TransactionalEventBus`).
Events owns the Outbox/Iggy profile choice according to the
[separate delivery profiles decision](./2026-12-03-separate-outbox-and-iggy-profiles.md);
neither Comments nor Blog may select a concrete transport or require an
Outbox source row for publication or projection completion.

## Sources of truth and ownership

Comments owns comment state and its internal per-comment revision. Events owns
envelope identity and the existing lifecycle wire contract. Blog owns its
derived count, exact-delivery receipts and per-post projection revision.
Search and public snapshot caches remain derived state. Blog must not query
private Comments tables.

## Invariants

### Allowed states

- An owner revision increases only on an actual mutation, transactionally.
- Existing lifecycle events invalidate the Blog count projection; the current
  approved/non-deleted total is read from the Comments owner port.
- A delivery replay or out-of-order event converges to the same absolute count;
  event IDs are exact identities, never a causal order.
- The Blog post projection revision increases under the post lock for every
  accepted lifecycle invalidation or non-dry-run reconciliation, including
  unchanged counts. This fences ABA and stale reads following a newer no-op.
- Search reindex is published only when the authoritative public count changes.

### Forbidden states

- Using ULID, timestamp, delivery order or a Blog revision as Comments state.
- Deriving public visibility from partial event payloads.
- Treating an unavailable Comments read as zero or acknowledging a failed
  authoritative count update.
- Serving cached comment bodies or moderation state when the Comments owner is
  unavailable or times out.
- Querying Comments-owned tables directly from Blog.
- Removing the highest per-post projection revision or regressing the cache generation.

## Non-goals

No global event sequence, shared cross-owner database transaction, synchronous
Blog write dependency, new event schema or new mounted public editor is introduced.
The existing Blog REST edit/delete commands require CAS.

## Data, transaction, and concurrency boundary

The Comments owner row stores a positive BIGINT revision with a declarative
CHECK constraint. Checked successor allocation and the mutation share the
existing tenant-scoped comment lock and transaction.

For Blog projection, the owner read occurs before the Blog transaction. The
consumer snapshots the post-owned `comment_projection_revision`, reads the current
public count through CommentsThreadPort, then opens a short Blog transaction.
It locks the tenant-scoped post and compares the current projection revision
with the observed revision. A mismatch causes rollback and a bounded retry.
On a match, Blog updates the absolute count and advances the post-owned
generation atomically with the delivery receipt (only for real events) and
conditional reindex request. The snapshot cursor reads the same post-owned
generation. Retention still preserves the highest actual receipt, but cannot
reset the generation; event IDs do not define retention frontiers. Target
deletion remains terminal. The forward migration backfills from the maximum
receipt revision per tenant/post. Stop old projection writers before migration;
mixed-version writes and downgrade are unsupported.

## Context dimensions

Tenant, target identity, comment identity and actor authority are inherited
from the canonical owner command/envelope. Locale belongs to the body
mutation, not revision identity. Channel is a consumer read gate, not owner
revision scope. Trace is envelope metadata. Timezone and currency do not
participate.

## Events and projections

Existing lifecycle events are invalidation signals, not visibility facts.
Blog obtains the current approved/non-deleted total from CommentsThreadPort
and does not order events by ULID, timestamp or delivery time. A provider
failure leaves the projection uncommitted and the event retryable; it is never
interpreted as zero. Public snapshots keep the separate Blog projection
revision and existing before/after live-read fence, but are never served when
Comments is unavailable or times out: Blog cannot prove that cached moderation
state is current. Degraded responses contain no items and set
`cachedSnapshot=false`; both storefronts suppress stale items and replies.
The bounded cache writer remains transition-only until count reconciliation,
then its cache-specific machinery can be removed while retaining the per-post
revision needed for projection concurrency. Search refresh remains a neutral
Blog-owned event only when the absolute count changes.

## Failure semantics

Overflow and invalid persisted counts abort the Blog projection transaction.
A failed or unavailable Comments port read leaves the event retryable and is
never interpreted as zero. Duplicate delivery cannot commit a second count
effect; a delayed event re-reads current owner state rather than applying stale
event payload. Sustained contention beyond the bounded retry count fails the
delivery for normal dispatcher retry.

## Migration and cutover

The Comments revision migration adds revision 1 to existing owner rows as a new
baseline, not historical event evidence, and initializes new rows at 1. It
refuses to discard the authority on downgrade. The published wire shape remains
unchanged; no canonical event digest regeneration is required for this Blog
cutover.

The existing Blog delivery ledger remains an exact-event receipt with the
generation assigned at delivery commit, not the current generation authority. Historical delivery deltas and event
IDs are not source-of-truth evidence. Reconcile persisted Blog counts from
authoritative Comments state with the bounded, cursor-based
`blog reconcile-comment-counts` operator command before declaring the
projection fully reconciled. The command does not invent event receipt
identities or mutate the Comments owner revision. It advances the Blog-owned
projection generation and repairs the absolute count, emitting a targeted
Search refresh only when the count changes. The degraded snapshot decision is fail-closed:
the existing cache writer/generation remains transition-only for post-cutover
observation, and no cached items are returned during owner failure. Remove
cache-specific machinery after reconciliation and external-consumer review,
while preserving the projection revision used by concurrent handler writes.

## Alternatives considered

Timestamp or monotonic process-local ULID generation cannot guarantee
cross-replica owner causality. Applying event-payload deltas cannot repair
out-of-order body/status/delete delivery. A second complete-state event would
duplicate owner data and require schema/registry/digest changes. Shared SQL
ownership would break independent deployment. A bounded authoritative owner
read plus an optimistic per-post projection revision avoids these costs.

## Verification

Run the Comments owner migration and mutation tests on SQLite and PostgreSQL,
including concurrent body/status/delete operations, no-ops, overflow and
transactional event publication rollback. Exercise out-of-order invalidations,
same-millisecond IDs, duplicates, concurrent deliveries, cross-post identity
collisions, restart, retention, authoritative count reconciliation, and
fail-closed behavior when a cached snapshot exists during a Comments outage.
The projection changes have authored tests only; no Rust test execution or
end-to-end acceptance is claimed.

## Consequences

The Comments owner remains the single state authority. Its revision is distinct
from thread position and Blog's post projection generation. It is exposed for
moderation and edit/delete admission through the read/command contract, never for event ordering.
Coordinate clients and provider deployment: old unresolved user write receipts
and journals without an expected revision must be reconciled, not replayed as
new decisions with fabricated versions. No new event schema is introduced. The Blog consumer cutover and fail-closed degraded-read policy are implemented;
the decision remains in progress until the command has been run for every tenant
and PostgreSQL acceptance is complete.
