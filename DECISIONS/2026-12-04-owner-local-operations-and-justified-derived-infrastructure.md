# Owner-Local Operations and Justified Derived Infrastructure

- Date: 2026-12-04
- Decision status: Accepted
- Implementation status: Implemented
- Owners: platform-architecture / all domain owners
- Extends: [Durable Comment Revision Authority](./2026-12-04-comment-revision-authority.md), [Separate Outbox and Iggy delivery profiles](./2026-12-03-separate-outbox-and-iggy-profiles.md)
- Supersedes: None
- Superseded by: None

## Context

The platform has strong durable-delivery, projection, cache, indexing and
reconciliation capabilities because some domains require them. Those patterns
must not become the default implementation for every ordinary CRUD feature.
Copying an Orders/Payments/Accounting workflow into Blog or another content
module creates extra writes, queues, migrations, retention, causal frontiers and
failure modes without necessarily improving the product.

A live owner query can also be incorrectly treated as a projection-consistency
problem. Conversely, removing an event or projection that has a real independent
consumer can break Search, degraded reads or other committed contracts. The
architecture therefore needs a clear admission rule, not a blanket "events good"
or "events bad" rule.

## Decision

**Owner-local SQL and typed domain services are the default.** Reads, validation,
ordinary CRUD, local counters, positions, revisions and state transitions remain
inside the owning module. A mutation that changes mutually dependent local state
uses one owner transaction. A read uses the owner query at the required
consistency level. A no-op does not create a mutation event.

**Cross-owner reads use owner ports.** A consumer reads another owner's public
contract with explicit tenant, actor, policy, channel, locale and deadline
context. It MUST NOT read private tables, and MUST NOT wait for an event projection
to answer a live request when an owner read port satisfies the contract.

**Events are for durable asynchronous cross-owner effects.** Publish a typed
fact only when a named external consumer needs it independently of the producer
request and requires durable retry/replay or independent deployment semantics.
Publish the committed fact through the host-selected
`rustok_core::events::TransactionalEventBus` in the same transaction as the
owner mutation. Events are not a generic audit trail of SQL statements, internal
steps, reads, counter updates or every changed column. A direct request/response
port remains correct when the caller needs an immediate result.

**Search execution is request/response, not event delivery.** Search queries,
suggestions, ranking, facets and live audience/authorization checks use the
Search-owned query ports and selected search provider, never an Events
publisher, consumer cursor, broker round trip or event completion wait.
Events may carry committed source changes and scoped refresh requests for
named Search/Index consumers. Search owns materialization, rebuild,
reconciliation, freshness and query failure semantics; Index remains an
optional read-model substrate. A paused or unavailable delivery backend may
delay refresh, but must not itself be a query admission condition once Search
is serving. Required owner checks still fail closed and the freshness contract
still applies; this is not permission to serve stale private data or to
bypass host startup admission. Full rebuilds and repair use authoritative
owner reads rather than treating retained transport history as the source of
truth. See the [Search/Index boundary](./2026-03-29-index-search-boundary.md).

**Outbox is delivery infrastructure, not a domain write model.** Domain modules
MUST NOT instantiate a concrete Outbox/Iggy transport, create a parallel
module-specific outbox/relay/retry queue, or read `sys_events` to reconstruct
business state. The Events runtime selects the delivery profile. Command
idempotency receipts remain a separate capability and are not removed merely
because their storage package is named after Outbox.

**Projections are optional read models.** Introduce one only for a demonstrated
query, latency, throughput, availability or isolation requirement that an owner
query/port cannot meet acceptably. The projection MUST identify its source owner,
actual consumers, allowed staleness, privacy gates, rebuild/reconciliation
procedure, causal identity, idempotency, retention and unavailable behavior.
It remains derived and must not become a second write authority. Prefer a direct
owner read for live correctness when that read meets the contract.

**Indexes require query evidence.** Every new relational index must correspond
to an actual production query shape and be justified against existing primary,
unique and composite indexes. Review filter predicates, tenant scope, ordering,
keyset columns, selectivity, partial predicates, leading-prefix overlap, write
amplification, storage and migration impact. Use representative PostgreSQL
`EXPLAIN (ANALYZE, BUFFERS)` evidence where safe. Do not add an index solely
because a column is a foreign key, tenant key, status, timestamp or sort field.
A Search document/index is a separate product capability and must use the
canonical Search/Index owner.

No new event, outbox, projection, cache invalidation index, transport-delivery
ledger, worker or relational index is admitted without a named current consumer
or a measured query/availability requirement. A consumer-owned projection
receipt/frontier is allowed only when required for idempotent application or
causal state and must not duplicate broker delivery state. Reuse an existing
canonical capability when it already satisfies the contract. A material change
to an accepted cross-owner event or projection contract requires an explicit ADR
and coordinated consumer cutover.

## Sources of truth and ownership

- Each domain owner owns its canonical persisted state and local transaction.
- A port exposes an owner's supported request/response contract without
  transferring database ownership.
- Events owns the typed event envelope and host-selected delivery profile.
- Outbox or Iggy is a transport implementation selected by the host, not by a
  domain module.
- Search owns search execution and its read-side documents; the source domain
  owns the data projected into them.
- Cache owns cache storage capabilities; the domain owner defines freshness and
  invalidation identity.
- Relational indexes are physical database access paths, not new sources of
  truth.
- Counters, snapshots, search documents and other projections remain derived.

## Invariants

### Allowed states

- Owner-local state changes commit atomically within the owner boundary.
- A cross-owner read uses the owner's typed port.
- A typed event is published only for an actual committed domain fact with a
  named external consumer and durable asynchronous requirement.
- A projection exists only while its consumers and freshness contract exist.
- An index exists only while its measured query benefit justifies its write,
  storage and migration cost.
- Existing accepted contracts remain active until a coordinated replacement is
  deployed, reconciled and verified.

### Forbidden states

- Events used as a synchronous query mechanism or as a history of internal SQL
  steps.
- Outbox/relay/retention infrastructure added without a named external consumer.
- A second queue, event stream, transport-delivery ledger or cache invalidation
  index that duplicates an existing owner capability.
- Live reads served from a stale projection when the authoritative owner read is
  available and required by the contract.
- Causal ordering inferred from UUID/ULID lexical order, wall-clock timestamps,
  or delivery order when an owner revision is required.
- Relational indexes added by column-name convention without query-plan evidence.
- Deleting an existing event, index, projection or receipt before all consumers
  and replay/recovery paths have completed a coordinated cutover.

## Non-goals

- This ADR does not remove transactional event delivery from Orders, Payments,
  Accounting, Inventory or any other domain whose accepted contract requires it.
- It does not weaken atomicity, idempotency, audit, privacy, authorization or
  recovery guarantees.
- It does not permit cross-module SQL or shared database transactions across
  owner ports.
- It does not remove the accepted Comments owner-revision contract or the
  existing Blog projection before its consumers are migrated.
- It does not prescribe a universal consistency level; each owner contract
  states its own requirement.

## Data, transaction, and concurrency boundary

Owner-local mutations use the owner's database transaction and canonical lock
order. A no-op commits no changed state and publishes no event. If a durable
external fact is required, the typed event write shares the same owner
transaction so the fact cannot commit without its publication obligation.

Consumers apply events idempotently and use owner-issued causal revisions when
the domain requires ordering. They must not infer causality from envelope IDs or
timestamps. Cross-owner reads preserve the port's context and deadline and do
not expose transaction handles across the boundary.

Index changes are migrations owned by the schema owner. They must be assessed
against the exact queries they serve, including both the PostgreSQL production
path and portable test dialects. A query-plan improvement does not authorize
dropping a constraint or changing domain semantics.

## Context dimensions

Tenant and actor scope are explicit on every cross-owner operation and event.
Channel, locale, policy and audience are included when they change the result.
Trace identifiers are diagnostic metadata, not domain identity or causal order.
Timezone and currency participate only when the underlying domain contract
requires them.

## Events and projections

The producer owns the fact; Events owns the envelope and delivery; the consumer
owns its derived projection. A typed event must state the exact committed fact
and enough identity to reject cross-tenant or cross-target reuse. Event schemas
are versioned under the canonical schema-release discipline.

A projection's cursor is distinct from the source owner's causal revision when
the consumer needs both. The consumer persists its own progress atomically with
the derived effect, and can rebuild/reconcile from authoritative owner state.
Search reindex requests are emitted only when the indexed document actually
changes. Cache invalidation uses one owner generation/tag strategy and never
requires enumerating cache keys.

### Pages and Taxonomy Search

Pages resolves public status, channel membership and the selected locale binding
in one owner read transaction. The cache holds the immutable artifact under
that binding's artifact ID. REST, GraphQL and Leptos share this policy. REST
revalidates conditional requests against the owner and the Leptos directory
reads its current membership from Pages. The event-driven cache rules in the
[published landing transport ADR](2026-11-10-published-page-landing-transport.md)
apply only to draining the retired Outbox-to-Iggy profile. Search retains
point refresh and explicit rebuild for Pages.

For a global Tag label or slug change or deletion, the Taxonomy writer asks
the registered Blog and Forum owners for attached post and topic IDs. The
owners read their links in the same transaction while the term's exclusive lock
prevents new foreign-key references from being admitted. The deletion path
captures those IDs before the term delete cascades. Each request is appended
through Events in the Taxonomy transaction. Missing attachment evidence or an event
write failure aborts the mutation. Search reloads current Blog posts and Forum
topics, with their dependent replies, so replay after later changes reconciles
the current source. Forum tag refreshes use the ordered Forum projection inbox
with a watermark scoped to the topic. An explicit tenant rebuild remains
available for repair and accepts retained broad reindex requests. SQLite deployments have no
PostgreSQL Search ingestion and therefore no global Tag Search publications.

## Failure semantics

- Owner-local query failures return typed owner errors; they are not converted
  to empty success.
- A failed durable event write rolls back the owner mutation.
- An unavailable owner port is not interpreted as an empty collection or zero
  count unless the contract explicitly defines that result.
- A projection failure is retried or reconciled; it does not silently advance
  its causal frontier.
- An index migration failure is surfaced and rolled back/recovered according to
  the migration contract; the application must not claim the index is present
  without schema evidence.

## Migration and cutover

This ADR establishes a platform-wide admission rule and does not retroactively
delete existing infrastructure. Every existing event/projection/index remains
until its current consumers and query paths are inventoried. A simplification
must:

1. identify all readers, writers, workers, cache paths, search payloads and
   transport consumers;
2. define the replacement owner query/port or derived contract;
3. provide authoritative backfill/reconciliation and a durable cutover fence;
4. deploy and verify the replacement before disabling the old path;
5. remove obsolete schema, worker and retention machinery only after no consumer
   or replay path depends on it.

### Review before migrating an event publisher

Before changing a module's delivery dependency, trace each publication to its
current producer transaction, registered consumer, and recovery contract. Check
whether a live owner query, typed port, or existing owner change cursor already
provides the required behavior. Migrate only publishers with a verified need for
durable asynchronous delivery. Record the actual consumer and the behavior that
depends on delivery. If repository evidence is incomplete, leave the current
publication in place while establishing the consumer contract.

Media illustrates the owner-cursor case. Translation refresh calls
`TranslationTargetProvider::read_changes` and persists its own position. The
Media provider serves that port from `media_translation_changes`. Media retains
the owner journal, commits it with translations and asset lifecycle changes,
and keeps replay-safe SQL receipts on provider apply. It stops publishing the
duplicate `translation.target.changed` fact. Other producers and the existing
wire contract keep their identities. Before rollout, check installation-specific
subscriptions for Media facts and drain accepted events through their existing
delivery route. The cutover changes no Media journal rows or cursors.

### Reactions publication cutover

Reactions owns the actor's selections, aggregate counts and repair results.
Blog and Forum read and mutate those facts through the existing Reactions
ports. The repository contains no subscriber for
`reactions.actor_state.changed` or `reactions.subject.reconciled`.
Reputation and achievements have no wired subscriptions for these facts.

Apply and repair commit their owner state and idempotency receipt together.
They stop producing both facts. The host keeps routing the inbound
`TargetDeleted` event to Reactions so deletion by a subject owner clears the
corresponding reactions. Existing event definitions remain decodable through
Events for retained deliveries, export and replay. They have no active owner
publisher. The cutover changes no owner tables, stored responses or offsets.

Before rolling out to an installation, inspect its registered artifact
subscriptions and external broker groups for either event family. Resolve any
installation-specific subscriber through a coordinated owner contract. Use the
existing drain and retention rules for already accepted deliveries. Verify
normal apply, retry, repair and deletion with receipts and aggregates intact
and with no new Reactions publications.

The Blog Comments projection is the first scoped application. Its detailed
sequence and open decisions are tracked in
[`rustok-blog` implementation plan](../crates/modules/rustok-blog/docs/implementation-plan.md#projection-simplification-and-infrastructure-budget-2026-12-04).
The accepted [Durable Comment Revision Authority ADR](./2026-12-04-comment-revision-authority.md)
continues to govern the causal cutover.

## Alternatives considered

- Emit an event for every owner mutation and internal state update — rejected:
  it turns the event stream into a duplicate database log and adds delivery,
  retention and ordering costs without a consumer.
- Use only synchronous cross-owner calls for every side-effect — rejected:
  it cannot provide independent durable retry/replay for effects that require
  asynchronous delivery.
- Materialize every read into a projection and add an index for each filter —
  rejected: it duplicates state and adds write amplification without measured
  benefit.
- Remove all events and projections globally — rejected: some domains have
  explicit durable side-effect and recovery contracts.

## Verification

- `npm run verify:adrs` and documentation-link verification.
- Review every new event against its named consumer and owner transaction.
- Review every new relational index against a representative PostgreSQL query
  plan and the existing index inventory.
- The native Pages route verified that a warm artifact cache leaves directory
  membership and visibility current after a channel move and unpublish, before
  the relay delivers either change. PostgreSQL Search verified that a replayed
  unpublish preserves a republished page and that an explicit Pages rebuild
  restores a removed document. The Blog PostgreSQL source test verifies that a
  tag attachment lookup observes changes made in the caller's transaction.
- For Blog Comments, execute the causal revision, replay, retention, count
  reconciliation, Search refresh and degraded snapshot scenarios on PostgreSQL
  before changing or removing the existing projection.

## Consequences

The platform keeps strong delivery where it is necessary without forcing the
same complexity onto every module. Owners retain simpler local transactions and
queries; asynchronous cross-owner effects remain reliable. New infrastructure
must earn its operational cost with a concrete consumer or measured query
benefit.
