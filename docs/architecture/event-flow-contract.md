---
id: doc://docs/architecture/event-flow-contract.md
kind: project_overview
language: markdown
last_verified_snapshot: snap_jsonl_00000021
source_language: markdown
status: verified
---

# Domain Event Flow Contract

This document captures the canonical path of a `DomainEvent` in RusToK: from a domain
operation to updating downstream read-side state.

## Canonical path

1. A domain operation changes owner state and records its event in the same
   database transaction through the host-selected
   `rustok_core::events::TransactionalEventBus`.
2. The selected Events profile delivers the committed envelope.
3. Consumers use stable event identity to apply effects and acknowledge
   completed work. Projections can lag behind the owner transaction.

An independently hosted writer sharing the same database resolves its publisher
through Events. An incomplete journal binding blocks publication during cutover.
The module build dispatcher and installer commands use this resolution for their
outgoing events. The Blog Comments audit handoff uses the host-injected
publisher and preserves the audit request UUID and source transaction.

Use the owner service and its database transaction for local operations. Use a
typed owner port for cross-owner reads and commands that need an immediate
response. Publish a fact through Events when a named external consumer needs a
durable asynchronous effect. [Owner-local operations ADR](../../DECISIONS/2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md)

Search follows the same rule: Search and suggestion queries, ranking, facets
and live authorization are direct Search/owner port operations, not event
messages or consumer waits. Events delivers committed source changes and
scoped refresh requests for Search/Index materialization. The Search owner
defines query availability and freshness independently of the selected Events
backend. See the [Search query boundary](../../crates/modules/rustok-search/README.md#query-and-event-delivery-boundary).

## Architecture boundary: Events first

Events is the single required platform delivery capability. Domain publishers
use the injected transactional Events writer; independent writers resolve it
through `rustok-events-module`. Outbox and Iggy are alternative delivery
backends behind Events, not parallel publication paths. The host composes and supervises worker tasks. Events owns the admitted
transport runtime and delivery lifecycle; business consumers own their durable
effects. `rustok-events` owns typed contracts, not delivery. Future backends such as
RabbitMQ must integrate behind Events and satisfy its atomic publication,
acknowledgement, retry/replay, readiness and cutover contracts. RabbitMQ is
not currently implemented or selectable.

Current server builds still compile both backends and assemble their workers
in `event_transport_factory.rs`; mandatory Outbox installation and direct
host dependencies remain open native composition work. One active route is
not evidence of single-backend build isolation.
See the [adapter implementation plan](../../crates/modules/rustok-events-module/docs/implementation-plan.md).

## Sources of truth

- `rustok-events` owns typed envelopes, payload schemas and validation.
- Events selects one delivery profile for the deployment. Domain modules own
  their business facts and publish through the shared transaction boundary.
- Outbox owns `sys_events`, retry and local delivery state in its profile.
  The tenant-scoped DLQ listing and audited replay command are also Outbox-owned;
  the server calls them through Events and supplies live operator authority.
- Iggy Connector owns broker selection and readiness. The Iggy profile owns
  its broker stream, offsets and the PostgreSQL handoff used before broker
  acceptance. Events owns the persistent consumer cursor, receive admission,
  exact ACK, physical DLQ send and cursor shutdown. Effect owners retain their
  durable completion evidence.

## Delivery profiles

The [accepted architecture](../../DECISIONS/2026-12-03-separate-outbox-and-iggy-profiles.md)
defines two alternative routes behind Events. Only one is admitted for new
publication; the historical Outbox-to-Iggy drain is not a third steady-state
choice.

```mermaid
flowchart LR
    MODULES[Domain modules] --> EVENTS[Events]
    EVENTS --> OUTBOX[Outbox]
    OUTBOX --> LOCAL[Local handlers]
    EVENTS --> WAL[PostgreSQL event journal]
    WAL --> IGGY[Iggy]
    CONNECTOR[Iggy Connector] --> IGGY
    BUNDLED[Optional bundled broker] --> CONNECTOR
    EXTERNAL[External broker connection] --> CONNECTOR
    IGGY --> CONSUMERS[Acknowledged consumers]
```

| Target profile | Database | Delivery |
| --- | --- | --- |
| Outbox | SQLite or PostgreSQL | Owner transaction writes `sys_events`. The relay awaits local handlers. |
| Iggy | PostgreSQL with logical WAL | Owner transaction records the event in WAL. A publisher sends committed events to Iggy. Consumers acknowledge completed work. |

In the standalone Iggy path, the publisher saves the highest WAL position
covered by durable broker acknowledgements. The next startup stops on an
unrecognized slot or a position beyond that evidence. See the
[journal contract](../../crates/modules/rustok-iggy/docs/README.md#postgresql-journal-startup).

The event payload lives in the PostgreSQL WAL until it is handed off to Iggy,
where the broker retains it for delivery. PostgreSQL keeps publication identity
and payload hashes in `iggy_event_publications`, the admitted WAL position in
`iggy_journal_checkpoint`, and handler acknowledgements in
`iggy_module_completions`. `owner_operation_receipts` stores command receipts
shared by the two profiles.

The default installer still applies the full migration history, including
Outbox's `sys_events` and the historical Forum step that attaches a legacy
event filter to it. Standalone Iggy bootstrap requires its own admitted
migration plan. The [first-release checklist](../../crates/libs/rustok-events/docs/implementation-plan.md#before-the-first-stable-release)
tracks that admission and the production-installer smoke.

Both admin clients offer `outbox` and `iggy`. The transitional `outbox_iggy`
route writes `sys_events`, then sends to Iggy. Installations draining that route
can see it in their status. The save endpoint accepts only `outbox` and `iggy`.
The standalone journal has integration evidence in
bundled and external modes. Server verification, remaining module dependencies
and cutover of pending deliveries are tracked in the
[Events implementation plan](../../crates/libs/rustok-events/docs/implementation-plan.md).

The profile applies to the deployment. Operators save the desired profile in
Events and activate it by a controlled restart. In the Iggy option, the
connector panel handles local broker enablement or the external endpoint, TLS,
username and password secret reference. Startup reports an unavailable
configured broker as an error. See the
[operator guide](../../apps/server/docs/event-transport.md).

## Component roles

### Publisher

The publisher owns the semantic meaning and required payload fields. It commits
the event with the business state and exposes owner reads through its own
contract.

### Consumer

Consumer:

- must be idempotent
- must recompute its state from the source of truth, not from local
  assumptions
- must not break the publisher's write-side contract
- must accept only envelopes that have been revalidated after decoding; JSON and
  MessagePack decoders are part of this trust boundary. JSON represents timestamps
  as RFC 3339 strings; MessagePack represents them as UTC microseconds.

## Module Event Listeners

Module-owned event listeners are published through the module's own runtime contract:

- `RusToKModule::register_event_listeners(...)` registers handlers in `ModuleEventListenerRegistry`;
- `apps/server` collects them through `ModuleRegistry::build_event_listeners(...)` and connects them to the common `EventDispatcher`;
- runtime dependencies for listeners are passed through `ModuleEventListenerContext` and `ModuleRuntimeExtensions`, not through host-owned manual wiring in `apps/server`;
- host shutdown requests a cooperative `EventDispatcher` stop, stops admitting new events, and drains already admitted dispatches plus their handler tasks before join returns; abort remains the emergency fallback after the host drain deadline.

This means the module owns its event consumers just as it owns its
`GraphQL`, `HTTP` and UI surfaces.

### What Is Not Considered an Event Listener

This contract does not include:

- cron/background jobs;
- relay workers;
- transport forwarders;
- long-running host maintenance tasks.

For example, Workflow cron and continuation polls are registered with the generic
`ModuleWorkScheduler`, not published as an `event_listener`.

## Acknowledged local root projections (2026-11-18; source only)

The Outbox relay's root `DomainEvent` path now uses the same explicit
`EventHandler` registry as sealed local delivery. It waits for every matching
module handler and returns handler, capacity, or listener-lifecycle failures to
the Outbox relay instead of acknowledging the row after an in-memory broadcast.
Events owns this local target. A root carried in `ContractEventEnvelope` follows
the identical acknowledged path; it cannot escape into the best-effort memory
transport just because its wire representation is sealed.
An initialized empty registry is valid when no module handler matches a root
event; an absent or inactive registry is not.

For `outbox`, the relay acknowledges only after local module handlers complete.
For server `outbox_iggy`, the relay acknowledges after Iggy accepts the
unchanged envelope. Independent topic cursors invoke the registered module
handlers and persist their result before advancing the broker position.
Publication and handler execution retain the same event identity and are
at-least-once. The first start follows the
[Iggy transition contract](../../DECISIONS/2026-12-03-independent-iggy-event-delivery.md).

The generic `EventBus.publish_envelope` broadcast API remains best-effort.
The Outbox root path does not broadcast to arbitrary EventBus subscribers; it
invokes only registered local module handlers through
`publish_root_envelope_and_wait`.
The in-process EventBus-to-Outbox compatibility bridge remains process-local
until its first outbox insert; business mutations requiring atomic event
durability must use `TransactionalEventBus`.

See the [accepted root-delivery decision](../../DECISIONS/2026-11-18-acknowledged-root-event-delivery.md).

## Content and Orchestration Events

A distinction must be made between:

- storage-owner domain events of a specific module
- orchestration/canonical-routing events
- helper/reindex events for legacy or shared paths

New scenarios should rely on typed storage-owner or orchestration events,
rather than endlessly extending the shared helper surface.

Translation workflow lifecycle uses the sealed
`TranslationWorkflowEvent` family. Job creation/cancellation/completion,
assignment changes, explicit blocked-item retry, proposal submission/approval,
apply request/completion/failure, and privileged recovery are published through
the selected Events writer in the same transaction as the Translation control-plane mutation.
Payloads contain stable workflow identity, revisions, counts, assignment actor
identity, and bounded technical outcome codes only. Source/target text,
proposal values, operator reasons, claims, roles, and owner receipts remain in
their owning records.

Workflow steps emit the sealed `WorkflowSignalEvent` using the step execution
ID as the envelope ID. The event and step receipt commit together through
Events. A receiving Workflow uses an exact `workflow.signal.<name>` selector.
The signal carries a bounded owner chain for cycle prevention, with workflow
configuration and context kept in the owner journal.

## Comments Lifecycle Events

`rustok-comments` is the canonical owner for comment lifecycle events. It publishes
`comment.created`, `comment.updated`, `comment.status_changed`, and
`comment.deleted` through the supplied transactional Events writer. `rustok-blog` consumes these
events as an idempotent projection: only active/deleted transitions change
`comment_count`, while every processed lifecycle event advances the Blog
public-comment snapshot cursor. The cursor is part of the snapshot identity, so
cache invalidation is revision-based rather than a key-enumeration path.

## Commerce Events

For the commerce family, the same principle applies:

- ownership of the event belongs to the specific domain/service layer
- projections and index updates go through the consumer path
- transport/runtime does not replace domain ownership

## Platform Build Events

`rustok-build` owns build lifecycle facts only: request, start, progress,
completion, cancellation, and failure. Production release admission, rollout,
activation, recovery, and their predecessor facts are owned by
`rustok-modules`; transports must not reconstruct those facts from build
completion.

## Retry and Resilience

For event flow, the following are mandatory:

- finite and observable retry
- backoff
- idempotent consumer operations
- replay-safe behavior

If a consumer is not idempotent, it does not conform to the platform event contract.

Idempotence must survive process restart and therefore cannot be based
solely on in-memory state. For business-effect consumers, a durable
processing key and DB constraint are needed. For example, event-triggered workflow
execution uses `(workflow_id, trigger_event_id)` and on redelivery
returns the already existing execution without re-running steps.

## Event Schema Releases

`rustok-events` publishes the contract schema artifact that covers the complete
event registry plus root and typed transport wire schemas. Its committed digest
baseline is a mandatory contract test: a field, serde shape, event type, or
schema metadata change fails until the artifact is deliberately reviewed and
updated.

The current release train accepts version-1 event schemas only. A breaking
payload change must use a new event type unless a future accepted ADR first
names the migration owner, supported reader versions, durable consumer offsets,
replay behavior, and retirement condition for the previous reader. Updating a
digest never substitutes for that migration contract.

## Remote Consumer Delivery

Remote consumers use one persistent broker cursor for both receive and
acknowledgement. An owner validates a delivery, persists a terminal result (or
recognizes its own durable idempotent result), and only then commits the exact
cursor offset. A processing, validation, or acknowledgement failure leaves the
offset uncommitted and terminates the owner process so its deployment supervisor
can restart it for redelivery.

`rustok-module-build-dispatcher` is the first owner-specific implementation of
this contract. In-memory consumer registries and per-partition re-subscribe
acknowledgement APIs are not valid remote-consumer paths because they cannot
prove that receive and acknowledgement use the same cursor.

### Specialized contract consumer ownership

For Forum Search, Product Index and Social Graph, the Events runtime owns the
Iggy connection, persistent cursor, receive admission, physical ACK, physical
DLQ publication and cursor shutdown. The host composes and supervises worker
tasks but does not publish a raw broker handle through `ServerRuntimeContext`.
Workers obtain an opaque `ContractConsumer` from `EventRuntime`.

Domain processors own event handling, idempotency, durable terminal receipts
and terminal-outcome selection. They do not retain `ContractConsumer` or
manage cursor lifecycle. They may invoke an Events-owned ACK or poison-send
capability only after the owner result is durable. For Social Graph, the
decoded path verifies the terminal Index/DLQ receipt and any Outbox retention
obligation before broker ACK; raw poison requires a durable neutral exact-byte
receipt before physical DLQ send and source ACK. Events owns the shared neutral
receipt lookup/claim/send/settlement protocol; the connector owns receipt storage.
Events derives the receipt identity from the admitted cursor group and exact
source delivery, and requires published/acknowledged state before neutral ACK.
Forum Search and Social Graph consult neutral receipts before decoded owner
effects, including when formerly rejected bytes become valid after a schema
change. Social Graph uses the now-validated envelope to discharge the matching
Outbox retention obligation before acknowledging that neutral result.
On raw redelivery Social Graph checks owner DLQ receipts by exact physical
source before choosing neutral poison. A terminal owner receipt authorizes
owner preparation and ACK only, while an unresolved owner choice blocks any
new neutral publication.
Canonical PostgreSQL poison reservations serialize by consumer group and source
coordinates under a shared transaction-scoped advisory fence, before receipt row
locks. Neutral reservation invokes the owner read guard on its own transaction;
owner reservation checks the neutral source on that same fence. Both commit
before external publication. Social Graph broker-delivered Index mutations also take the same fence before
owner admission and commit a physical completion with the Index inbox and
Outbox retention. Both poison stores reject completed physical sources.
This does not fence independent replay-oriented logical projections or reconstruct
historical inbox source coordinates. Undecodable redelivery can recover an
existing positive physical result by exact coordinates and raw SHA-256, prepare
the owner's Outbox obligation, and ACK through Events after excluding neutral
poison. A conflicting identity fails closed. Retain completions without TTL:
cursor ACK or Outbox pruning alone does not prove a source is non-replayable.
Compaction needs a durable source-incarnation-bound replay floor covering
reset, restore and recreation; no automated compaction is admitted yet.
The persistent Iggy connector cursor checks its pinned topic incarnation and
policy at open, after receiving bytes and before ACK. Observation failure
invalidates that cursor. Social Graph canonical server startup also pins
the group-wide physical receipt namespace to the verified Events route in
SQL before retention preparation and cursor opening. Concurrent startups
must agree. Unbound historical owner or neutral decisions cannot be assigned
to the current route automatically. The Social Graph owner's offline
adoption command requires independent historical provenance and an explicit
operator attestation of quiescence, then records the first binding and
evidence digest atomically under non-waiting SQL receipt locks. This is
manual reconciliation, not automatic provenance verification or a route
transition. Unknown or mixed histories remain blocked. A durable append-only
admission generation supports audited CAS pause and same-route resume.
Canonical workers must match the open generation around cursor open/poll;
already admitted work may settle. Operators must separately stop all hosts
and prove old-route drain; neither pause nor resume changes the fingerprint.
The Events facade exposes strict paused broker drain observation (no group
members, persisted policy, complete retained history, exact committed tails,
repeated identity checks). The Social Graph owner provides a separate SQL
preflight bound to the paused generation, rejecting unresolved owner/neutral
receipts and optionally checking the canonical global Outbox drain. Standalone
journal settlement uses the closed, confirmed, idle and route-bound slot.
The Social Graph owner can now record coordinated drain observations with
an Events-owned read-only existing-broker observer, matching receipt coordinates to the observed
broker tails and checking SQL source obligations in the same transaction
as the evidence write. Evidence is bound to one paused generation; resume
invalidates its current eligibility. External quiescence remains mandatory,
and the record is not a transition capability. The owner CLI can record,
show and revalidate the exact paused-generation observation without creating
broker resources. The persisted profile is rechecked under SQL locks.
Commit-time transition revalidation remains separate.
These guards are not an atomic broker fence or proof that earlier offsets cannot replay;
metadata-preserving restore remains outside the observed identity.
Stop old workers before
mixed-version rollout; unguarded maintenance/direct SQL writers are not admitted.
The host/domain still selects poison and satisfies owner-specific ACK obligations.
Post-ACK receipt bookkeeping
remains best-effort and cannot reverse a committed broker ACK.

## Event Data Classification

Shared event payloads contain only facts required by downstream owners. Contact
data, rendered bodies, credentials, and mutable profile snapshots remain with
their owner and must not be placed in durable transport records. For example,
`user.account_registered` contains only `user_id`; consumers that need private
user data must use the owning service's authorized read contract.

## What Not To Do

- do not bypass the selected transactional Events writer for cross-module
  events that must commit with an owner mutation; use
  `TransactionalEventBus::append_contract_in_tx` for a fresh sealed fact
  that must never fall back to publication outside the transaction
- do not treat event payload as the only long-lived storage format
- do not transfer canonical ownership of events to the host layer
- do not build a new consumer path without updating local docs and the central contract

## When to Update This Document

This central contract needs to be updated if any of the following changes:

- ownership of an event family
- the canonical publisher path
- a consumer class
- retry/runtime semantics
- event schema release discipline
- the role of `rustok-events` or `rustok-outbox`

When doing so, first update the local docs of the publisher and consumer, then the central
docs.

## Related Documents

- [Module Architecture](./modules.md)
- [Channels and Real-time Surfaces](./channels.md)
- [Platform Diagrams](./diagram.md)
- [Module Platform Crate Registry](../modules/crates-registry.md)

## Acknowledged sealed local listeners (2026-11-01; source only)

Existing EventHandler/module registry/dispatcher/EventBus/Memory now offer explicit sealed
opt-in through `start_with_contract_delivery`. Handlers validate the canonical frame and are
awaited under bounded concurrency; unbound/closed/no-handler/capacity/failure paths refuse local
acknowledgement. A Weak bus binding follows the running task's lifecycle and avoids handler/bus
cycles. Root wire/API shapes remain unchanged. The generic broadcast API stays best-effort; the Outbox
relay's root path has a separate acknowledged local module-handler boundary, documented below.
In the deployed Outbox profiles, Outbox remains the
single durable retry/DLQ owner.

For `outbox`, the relay target awaits required sealed local handlers. In server
`outbox_iggy`, Iggy accepts the unchanged envelope and its module consumer
awaits the required sealed handlers. An unsuccessful handler leaves the
consumer position pending. Artifact exact/wildcard subscriptions validate and
durably enqueue original-source sealed frames in the acknowledgement path,
retaining the existing root representation.

The Inventory owner now emits quantity-free `inventory.reservation.changed` v1 for fresh positive
identity/anonymous reserve/release on its counter/receipt transaction. Replay/zero/adoption emit
none. Current actor remains envelope metadata, not saved payload reconstruction. Explicit Search
refetch serializes PostgreSQL product writes/rebuilds/deletes before fresh reads. No root fallback,
Product refresh/revision impersonation, raw-table pipeline or C/host publisher is introduced.

This is source wiring, not runtime certification. Canonical Rust digests, scoped compilation,
actual relay/Iggy/restart/lag/Search concurrency and generic Index's Inventory-owned source /
revision remain open; Product step 8 is incomplete. See the [source packet](../../crates/modules/rustok-inventory/contracts/evidence/reservation-events-source.json)
and [delivery decision](../../DECISIONS/2026-07-17-sealed-typed-event-families.md#acknowledged-local-contract-listeners-2026-11-01).

## Durable consumer retention acknowledgements (2026-11-18)

Outbox retention is consumer-aware. Each durable consumer registers the event
types it requires; a dispatched `sys_events` row remains retained until every
registered consumer for that type acknowledges the canonical event ID. The
generic Outbox owner stores registrations and acknowledgements and never reads
consumer-owned receipt tables.

Notifications registers through the Events intake adapter before retention
starts and commits its Outbox acknowledgement in the same transaction as its
accepted intake receipt or permanent rejection. The injected Events SQL source
owns `sys_events` selection and source locking; Notifications supplies its own
terminal-ID exclusion subqueries and never reads the source table directly. Retryable intake failures leave the event unacknowledged.
This protects an existing row through a prolonged consumer outage; it cannot
reconstruct historical rows already pruned before the consumer was registered.
See the [consumer-retention decision](../../DECISIONS/2026-11-18-outbox-consumer-retention-acknowledgements.md).

## Inventory source canonical continuation (2026-11-02; source only)

Changed facts use retained change UUIDs and positive Inventory versions on the actual caller
transaction. Final explicit baseline activation uses the globally unique original baseline UUID;
Building seeds emit no per-SKU ready facts. Current actor is forwarded; journal/status reads
never reconstruct historical publication.

Compiled required-module policy refuses unmatched Inventory source/reservation frames before
Iggy broker-only success. With a match, local completion is awaited after primary acceptance;
errors retain the same frame for retry. Product remote-only primary/cursor routing is preserved.
Memory uses the same bounded registry. No production source listener is selected. This is not
remote cursor, Index persistence or exactly-once evidence.
[Owner evidence](../../crates/modules/rustok-inventory/contracts/evidence/source-delivery-source.json)
keeps current-authority Distribution source, durable initial replay, generic Index worker/ACK,
digest/compiler/backend/runtime and step-8 gates false. No live baseline before real handlers
plus operator preflight/recovery.

The Social Graph prepared consumer carries its physical group through the
Events cursor, owner receipt, positive completion and raw recovery paths.
Physical poison identities remain group-scoped; the Index inbox source and
logical Outbox consumer key remain stable. The original namespace is still
the only admitted runtime group. Selecting a fresh successor is intentionally
blocked until commit-time cutover authority and target admission are defined.

Durable successor reservation is now implemented: the owner revalidates the
old drain and records one unique reserved group per exact paused generation
under the same SQL locks. The target fingerprint is intent only. Resume
invalidates the reservation; normal binding/adoption cannot activate a
reserved name. A subsequent transition must prove target readiness and
revalidate the old source at the commit boundary before changing selection
authority. Reservation does not create a broker group or seed offsets.

Target admission now records a separate pristine boundary for the reserved
successor: an independently admitted route, existing idle group, complete
empty domain history and absent offsets in all partitions. The owner checks
the old drain and reservation under SQL write exclusion before persisting the
boundary. It refuses nonempty targets instead of skipping data. This is an
offline observation only; source rebinding, commit-time revalidation and
atomic activation are still required.

The owner now has a closed SQL handover API: exact live observations of
both routes must match saved evidence, then successor binding, paused
initial epoch and predecessor retirement commit together under write
exclusion. Retirement serializes with resume, and historical observations
lose current eligibility. This is not yet an operational cutover: source
release (including journal/publisher rebinding) and successor runtime
admission are pending. The operator CLI exposes status only for this step.

The next publisher rebind precondition is deployment-wide: all canonical
journal topics and actual/required group inventories must be verified on
both routes, with exact old tail ACKs and pristine target offsets. Events
now has this read-only preflight plus global neutral receipt coverage, idle
confirmed WAL and durable host completion checks. Unknown neutral history
and reuse of a target physical group with neutral history are blockers.
The existing checkpoint remains untouched; other owners' logical and
physical receipt authorities and global publisher route release still need
coordination. Social Graph proof alone cannot authorize a global rebind.

The global offline journal preflight now requires explicit, exact owner
coverage of every observed non-host topic/group on both routes. A port
cannot claim a host group, duplicate a pair or leave an observed group
unmapped. Ports inspect their own durable authority within the same SQL
transaction as global neutral and WAL checks. Social Graph supplies a port
backed by the current paused reservation and both saved boundaries. Forum
Search, module build and any other additional owners need their own checks;
no checkpoint or source release is granted by this preflight.

Independent Module Build dispatch follows the same Events boundary as other
specialized consumers: resolve the admitted subscription from the Events
database, expose only validated owner delivery identities, commit the owner
result, then acknowledge through Events. The host may configure a concrete
broker, but neither a missing nor a retired journal authorizes fallback to
that broker's legacy cursor. A new backend must provide the required Events
delivery contract rather than introducing a direct queue reader in an owner.
