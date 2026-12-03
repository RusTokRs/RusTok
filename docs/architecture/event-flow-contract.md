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

The [proposed independent Iggy delivery decision](../../DECISIONS/2026-12-03-independent-iggy-event-delivery.md)
records the planned cutover and its recovery requirements.

## Canonical Path

1. Domain/service layer performs a business operation.
2. The write-side state change and outbox write occur in a single transaction.
3. `rustok-outbox` delivers the event to the transport/runtime layer.
4. Registered consumers update projections, indexes and other
   downstream surfaces idempotently.
5. UI and API read projections subject to delivery lag and consumer convergence; enqueue or
   relay publication alone is not a read-consistency barrier.

## Sources of Truth

- canonical event contracts live in `rustok-events`
- compatibility re-export may exist in `rustok-core`, but must not
  replace ownership
- transactional delivery contract lives in `rustok-outbox`
- consumer-specific semantics must be reflected in local docs of the publisher and
  consumer

## Component Roles

### Publisher

Publisher:

- owns the semantic meaning of the event
- defines mandatory payload fields
- publishes the event through the canonical write path

Publisher must not treat the event bus as its read-model API.

### Outbox/Runtime Layer

`rustok-outbox` is responsible for:

- transactional persistence
- retry/backoff
- delivery bookkeeping
- predictable runtime contract for consumers
- rejecting root and typed-family envelopes whose metadata, registered schema,
  or semantic payload validation fails before persistence or relay

`rustok-outbox` remains a `Core` module, not a support utility.

### Global delivery profiles

Business publishers use `rustok_core::events::TransactionalEventBus` and
`rustok-events` envelopes. The host injects the chosen transport. Outbox and
Iggy implement the shared publication contract.

The server selects one process-wide delivery profile, never a tenant-specific
broker setting. `outbox` is the durable single-node default; and
`outbox_iggy` is the durable high-throughput/multi-process path. Both profiles
write business state and the outbox record atomically. Only `outbox_iggy`
depends on Iggy.

The [accepted separate-profile target](../../DECISIONS/2026-12-03-separate-outbox-and-iggy-profiles.md)
uses the PostgreSQL event journal and Iggy without Outbox in the Iggy
profile. SQLite remains supported by the Outbox profile. The current
runtime follows the existing write-through-Outbox contract until cutover.

The desired profile is persisted separately from tenant `platform_settings`
and becomes active after a controlled restart. The runtime does not fall back
from `outbox_iggy` when Iggy is unavailable; it fails explicitly so
operators cannot mistake a degraded topology for a healthy one. Deployment
secrets and Iggy endpoints stay outside the operator profile UI.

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

For example, `WorkflowCronScheduler` remains a separate background runtime path and is not
published as an `event_listener`.

## Acknowledged local root projections (2026-11-18; source only)

The Outbox relay's root `DomainEvent` path now uses the same explicit
`EventHandler` registry as sealed local delivery. It waits for every matching
module handler and returns handler, capacity, or listener-lifecycle failures to
the Outbox relay instead of acknowledging the row after an in-memory broadcast.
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
apply request/completion/failure, and privileged recovery are written to the
outbox in the same transaction as the Translation control-plane mutation.
Payloads contain stable workflow identity, revisions, counts, assignment actor
identity, and bounded technical outcome codes only. Source/target text,
proposal values, operator reasons, claims, roles, and owner receipts remain in
their owning records.

## Comments Lifecycle Events

`rustok-comments` is the canonical owner for comment lifecycle events. It publishes
`comment.created`, `comment.updated`, `comment.status_changed`, and
`comment.deleted` through the transactional outbox. `rustok-blog` consumes these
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

## Event Data Classification

Shared event payloads contain only facts required by downstream owners. Contact
data, rendered bodies, credentials, and mutable profile snapshots remain with
their owner and must not be placed in durable transport records. For example,
`user.account_registered` contains only `user_id`; consumers that need private
user data must use the owning service's authorized read contract.

## What Not To Do

- do not publish cross-module events bypassing the outbox if transactional
  consistency is needed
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
This is not another event bus, in-memory fallback queue or domain publisher; Outbox remains the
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

Notifications registers before retention starts and commits its Outbox
acknowledgement in the same transaction as its accepted intake receipt or
permanent rejection. Retryable intake failures leave the event unacknowledged.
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
