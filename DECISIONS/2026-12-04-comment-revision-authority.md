# Durable Comment Revision Authority

- Date: 2026-12-04
- Decision status: Accepted
- Implementation status: In progress
- Owners: rustok-comments / rustok-events / rustok-blog
- Extends: [Comments-to-Blog reply count projection](./2026-07-16-comments-blog-event-projection.md)
- Supersedes: [Comments-to-Blog Monotonic Snapshot Cursor](./2026-09-22-comments-blog-monotonic-snapshot-cursor.md)
- Superseded by: None

## Context

The earlier snapshot cursor correctly distinguished a Blog post's processed-state
generation from envelope identity, but treated ULID order as comment causality.
Random suffixes and clock skew make that assumption false. A newer body-only
event also lacks the visibility fact needed to supersede a delayed moderation
event. Both defects can strand a public count in the wrong state.

## Decision

Comments owns a positive, durable per-comment revision on its comment row.
Create initializes it to 1; each committed body change, moderation transition
or soft deletion advances it exactly once under the owner mutation lock.
Identical body/status requests are no-ops. The revision is not a public edit
CAS token and is independent of timestamps and event IDs.

The target event contract carries the exact tenant, target and comment identity,
the committed owner revision, and the complete resulting visibility state
(including deletion) for every relevant mutation. It must use the canonical
host-selected Events transactional writer (`rustok_core::events::TransactionalEventBus`).
Events owns the Outbox/Iggy profile choice according to the
[separate delivery profiles decision](./2026-12-03-separate-outbox-and-iggy-profiles.md);
neither Comments nor Blog may select a concrete transport or require an
Outbox source row for publication or projection completion.
Published event types are not reinterpreted or
modified in place; the new fact follows the
[event schema release discipline](./2026-07-23-event-schema-release-discipline.md).

## Sources of truth and ownership

Comments owns comment state and revision. Events owns envelope identity and
the typed wire contract. Blog owns its derived count, per-comment applied
owner revision and per-post projection revision. Search and public snapshot
caches remain derived state. Blog must not query private Comments tables.

## Invariants

### Allowed states

- An owner revision increases only on an actual mutation, transactionally.
- The consumer accepts a strictly newer authoritative revision even when
  intermediate facts were delayed; a complete resulting state is sufficient.
- An equal revision is a replay only if the authoritative facts agree.
- The Blog post projection revision increases independently for every accepted
  state fact, including a body edit with unchanged visibility.

### Forbidden states

- Using ULID, timestamp, delivery order or a Blog revision as owner causality.
- Advancing the visibility frontier using a fact without visibility state.
- Acknowledging a failed counter, conflicting identity or exhausted revision.
- Removing the latest owner frontier or regressing the post cache generation.

## Non-goals

No global event sequence, shared cross-owner database transaction, synchronous
Blog write dependency, or new public editor CAS contract is introduced.

## Data, transaction, and concurrency boundary

The owner row stores a positive BIGINT, with a declarative CHECK constraint.
Checked successor allocation and the mutation share the existing tenant-scoped
comment lock and transaction. The target state fact and owner receipt must
commit with it. Blog applies its state fact under the post lock, updating the
counter, delivery evidence, projection revision and reindex atomically.
Retention selects only superseded eligible facts and preserves the maximum
committed post projection revision. Target deletion remains terminal.

## Context dimensions

Tenant, target identity, comment identity and actor authority are inherited
from the canonical owner command/envelope. Locale belongs to the body
mutation, not revision identity. Channel is a consumer read gate, not owner
revision scope. Trace is envelope metadata. Timezone and currency do not
participate.

## Events and projections

The new state fact is authoritative for the consumer's visibility calculation.
The current event-ID based Blog path is not a completed implementation of
this decision. Public snapshots keep the separate Blog projection revision
and the existing before/after live-read fence; invalidate the pre-cutover cache
namespace. Search refresh remains a neutral Blog-owned event when the count
changes.

## Failure semantics

Overflow and invalid persisted state abort the owner transaction. Older
authoritative revisions have no effect. Equal revision with inconsistent
facts fails closed. Duplicate delivery cannot commit a second counter effect.
Unavailable Comments must not be interpreted as zero comments during repair.

## Migration and cutover

The initial migration adds revision 1 to existing owner rows as a new baseline,
not historical event evidence, and initializes new rows at 1. It refuses to
discard the authority on downgrade. The published wire shape remains unchanged
in this storage slice. Before activation of the new consumer, admit the new
typed fact through the canonical schema digest generator, define the
deployment/drain boundary, and obtain authoritative Comments snapshots through
an owner port. Reconcile Blog counts and revision frontiers under a durable
fence; do not infer missing state from old partial facts. Preserve canonical
comment data and make pre-cutover cached snapshots unreachable. Complete the
producer/consumer cutover together rather than retaining two competing
visibility authorities.

## Alternatives considered

Timestamp or monotonic process-local ULID generation cannot guarantee
cross-replica owner causality. A separate body-only frontier still cannot
repair missing status facts. Shared SQL ownership would break independent
deployment. A full resulting owner fact and durable revision avoid these
failure modes.

## Verification

Run the Comments owner migration and mutation tests on SQLite and PostgreSQL,
including concurrent body/status/delete operations, no-ops, overflow and outbox
rollback. Verify the canonical event digest artifact and all producer and
consumer contract fixtures. Exercise permutations, clock skew, duplicates,
restart, retention, authoritative reconciliation and snapshot invalidation
across the actual Blog consumer. The storage slice has authored tests only;
no execution or end-to-end acceptance is claimed.

## Consequences

The owner storage becomes the single causal authority. The additional revision
is intentionally distinct from the existing thread position and post snapshot
generation. The implementation remains in progress until event admission,
consumer cutover and reconciliation are complete.
