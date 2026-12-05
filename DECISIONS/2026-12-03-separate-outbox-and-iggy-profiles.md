# Separate Outbox and Iggy delivery profiles

- Date: 2026-12-03
- Decision status: Accepted
- Implementation status: In progress
- Owners: rustok-events, rustok-outbox, rustok-iggy, rustok-core, apps/server
- Extends: [Acknowledged local root-event delivery](./2026-11-18-acknowledged-root-event-delivery.md)
- Supersedes: None
- Superseded by: None

## Context

The current Events profiles are `outbox` and `outbox_iggy`. Both write source
events to `sys_events`. The latter publishes to Iggy through an Outbox relay
and dispatches module effects through independent Iggy cursors. The cursor
worker still binds completion and retention to the Outbox source row.

The desired operating modes are a self-contained Outbox profile for simple
deployments and a high-load Iggy profile whose events bypass Outbox throughout
capture, publication, and consumption.

## Decision

Expose two delivery choices in Events. The **Outbox** profile commits the event
with the owner mutation and delivers it through its relay to acknowledged
local handlers. An installation can run this profile without Iggy.

The **Iggy** profile uses Iggy as its delivery queue and supports a local or
external broker through Iggy Connector. New events in this profile create
zero Outbox source rows, relay attempts, or consumer holds. The high-load
profile needs an atomic handoff from owner transactions to Iggy before it
can be activated. Admission includes the handoff and consumer prerequisites.

The Iggy handoff uses PostgreSQL transactional logical messages.
The owner transaction writes the canonical envelope to the journal and a
publisher forwards committed messages to Iggy. The application keeps the
existing synchronous owner transaction and typed event contracts. PostgreSQL
supports both profiles. SQLite supports the Outbox profile.

## Sources of truth and ownership

- Events defines the deployment-wide profile and publisher contract. The host
  composes the selected writer, publisher, and consumers.
- Business publishers use `rustok_core::events::TransactionalEventBus` with the
  host-selected transport. Outbox and Iggy implement that contract. Only the
  Outbox profile and the drain of existing Outbox work need the Outbox runtime.
- The publishing owner and its transaction remain authoritative for the
  business fact. `rustok-events` owns the validated envelope and stable event
  identity.
- Outbox owns SQL source rows and local-delivery acknowledgements in the
  Outbox profile. Iggy owns retained messages, offsets, and consumer groups
  in the Iggy profile. Iggy Connector owns broker selection and connection
  settings.
- Effect owners keep durable evidence for replay of already completed effects.
  That evidence identifies the event and validated envelope within the
  proper consumer scope and has a retention policy independent of Outbox.

## Invariants

### Allowed states

- A rolled-back owner transaction creates no deliverable event. A committed
  owner transaction preserves the exact event for delivery after process
  failure.
- A durable publication can precede asynchronous handling. Repeated delivery
  uses the same event identity. Acknowledged consumer offsets follow durable
  completion of required effects.

### Forbidden states

- An active Iggy profile appends to Outbox, runs an Outbox publisher, or
  requires an Outbox row to admit new broker deliveries.
- A process acknowledges a committed event merely because an asynchronous
  in-memory task was scheduled or because a broker send was attempted.
- The application falls back to the other profile during an outage or silently
  reassigns historical events to a new route.

## Non-goals

Changing domain ownership, replacing the synchronous business database with
event sourcing, and changing the wire format are outside this cutover.

## Data, transaction, and concurrency boundary

The selected publisher must cover root and sealed envelopes, including
existing write-once calls and transaction-only owner helpers. Write-once
admission must preserve deterministic identity and conflict detection.

The replication position advances only after
durable broker acceptance of every routed event through that committed
transaction. A partial send or crash can replay a transaction. Publishers and
handlers must retain and verify the original identity and scope on replay.

During initial cutover, record the idle slot's identity and initial position.
Persist the furthest position authorized by broker acceptance before sending
WAL feedback. A checkpoint can cover a batch of complete transactions. A
restart with PostgreSQL feedback behind that checkpoint can replay safely, but
a slot ahead of the checkpoint is incompatible and cannot admit new events.
Bind the checkpoint to the admitted broker route before accepting new events.
Once bound, the journal can accept new events while the publisher is offline
as long as PostgreSQL retains the admitted WAL. During idle periods, use a
PostgreSQL heartbeat transaction to advance past unrelated WAL in replication
order.

## Context dimensions

The profile, broker readiness, and transition are deployment-wide and subject
to host authority. Tenant, principal, correlation, trace, and other domain
metadata stay within the validated envelope and its existing policy contract.

## Events and projections

The boundary covers local listeners, broker consumers, cache invalidation,
artifact projections, retries, poison handling, and operator delivery status.
The Iggy profile must expose broker and handoff progress without interpreting
Outbox counters as its queue depth. Both admin clients expose the same
profiles and connection prerequisites.

## Failure semantics

Unavailable Iggy leaves accepted work recoverable at its durable handoff.
Consumer failures leave the relevant broker position pending until required
effects complete or the delivery is durably quarantined. A lost handoff,
retention gap, or incompatible route must stop admission or processing with
actionable status.

## Migration and cutover

Drain old publications and consumer obligations under their pinned route.
The standalone Outbox drain preflight checks fresh pending rows, failed rows,
unfinished broker positions, open attempts, and required acknowledgements.
Preserve recoverable failures and replay evidence. After the preflight and
while event writers are paused, use the
[`rustok-iggy-journal` initialization command](../crates/modules/rustok-iggy/docs/README.md#initialize-the-first-checkpoint)
to record the starting WAL position for the first Iggy activation. Switch the
publisher generation and selected profile under controlled quiescence. Prove that
only the admitted writer accepts new events and that a restart resumes the
same publisher and consumer positions. Use explicit stop/drain boundaries
when returning to Outbox.

A separate Product process using the same writer database follows the admitted
journal. Pause its commands and drain its pending Index refreshes that depend on
historical Outbox causes before initializing the checkpoint. Restart the
process after the publisher admits the Iggy route. The Product Index refresh
cursor still advances atomically with the typed Events publication.

At activation, this decision replaces the write-through-Outbox portion of
[Global event delivery profiles](./2026-07-23-global-event-delivery-profiles.md)
and [Independent Iggy publication and module delivery](./2026-12-03-independent-iggy-event-delivery.md)
while retaining their host-owned selection and independent handler semantics.

## Alternatives considered

- A direct SDK call after the database commit leaves committed mutations
  exposed to event loss if the process exits before publication.
- Publishing before commit can deliver events for rolled-back mutations.
- Retaining Outbox ahead of Iggy preserves atomicity but keeps the exact
  coupling that the standalone Iggy profile is meant to remove.

## Verification

- The PostgreSQL journal integration suite ran against PostgreSQL 18.6 and
  Iggy 0.10 in both connector modes. Both tests cover root and typed events
  without an Outbox table, rollback, a missing slot, and a partially published
  transaction that leaves the confirmed WAL position unchanged. Startup
  rejects a replication connection to another database, a publication that
  includes a table, and a second reader of the same slot. The bundled case
  also checks the connector closes the broker listener at shutdown. Both
  modes exercise batched confirmation, publisher restart, and rejection of a
  replacement slot with the same name and an unproved WAL position. Both
  reject a different broker stream and confirm idle WAL progress without
  publishing a heartbeat to Iggy. Graceful stop checkpoints a partially
  filled publication batch and lets an admitted handler complete before
  closing its cursor. Publisher shutdown also checks release of its PostgreSQL
  slot ownership. Both connector fixtures use the checkpoint command
  and verify that repeated initialization fails. A PostgreSQL run with
  the documented SQL grants accepted one of two concurrent initializations
  and preserved the slot's original position on a later retry.
  An initialized checkpoint without an admitted broker refuses a new event
  and leaves the owner transaction and publication evidence unchanged after
  rollback. Both connector fixtures verify delivery of an event written while
  the confirmed publisher is stopped.
- The standalone Outbox server integration test verified transactional
  rollback, delivery of a committed event to its module handler, and
  acknowledged completion on SQLite and PostgreSQL with Iggy stopped.
- The standalone drain preflight passed on SQLite and PostgreSQL. It refused
  pending events, missing consumer acknowledgements and unsettled broker
  positions. The PostgreSQL case also rejected a concurrent writer lock. The
  legacy cutover resumed using the same broker boundary after an injected
  failure between broker confirmation and SQL settlement.
- A standalone module consumer test covers a failed handler that leaves the
  broker offset pending, then processes the event after reopening. Durable
  completion evidence prevents the same wire event from repeating effects
  when redelivered at a later offset.
- The server Notifications fixture exercised a PostgreSQL owner transaction,
  the standalone publisher, real bundled and external Iggy, and the
  Notifications intake decorator, with no `sys_events` table. It covered
  rollback, an unacknowledged delivery on downstream failure, retry without
  another inbox row, a typed event, and worker shutdown before broker close.
- The server starts standalone Iggy with either connector mode and no Outbox
  table, relay or retention worker. SQLite refuses this profile before starting
  either delivery path. The standalone Product fixture writes a pending Index
  refresh through the bound PostgreSQL journal without `sys_events`.
- The Leptos admin passed 16 Events and Iggy Connector tests. Next.js passed
  17 tests of the same surfaces and the admin type check. The checks cover the
  profile choices, legacy profile display and bundled/external connector state.
- Exercise rollback, partial multi-event publication, worker and broker
  restart, redelivery, duplicate identity conflicts, cursor restart,
  multi-replica admission, and controlled cutover of pending and failed work.
- A local server fixture compared the three active delivery paths on PostgreSQL
  16.13 and Iggy 0.10.0. Each run submitted 200 transactions with four in flight.
  Each transaction wrote a business row and an event. Timing stopped once the
  handler had seen all events and the profile's acknowledgements were recorded.
  Over three runs per profile, median time was 3.833 s for PostgreSQL Outbox,
  1.646 s for bundled Iggy, and 1.690 s for external Iggy (52, 122 and 118 events/s).
  The fixture used the default Outbox polling interval of one second, default
  connector settings and a local broker. This measures that burst workload and
  does not establish sustained production throughput.

## Consequences

The Iggy profile depends on PostgreSQL logical replication and WAL retention
operability. Existing SQLite plus Iggy installations must drain their old
route and select Outbox or migrate to PostgreSQL before selecting the
standalone Iggy profile.
