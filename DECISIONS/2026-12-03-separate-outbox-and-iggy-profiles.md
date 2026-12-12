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

Both profiles implement the transactional outbox pattern. In this decision,
capitalized **Outbox** refers to the SQL relay implementation, not the pattern
or the Events contract. The Iggy handoff uses PostgreSQL transactional logical messages.
The owner transaction writes the canonical envelope to the journal and a
publisher forwards committed messages to Iggy. The application keeps the
existing synchronous owner transaction and typed event contracts. PostgreSQL
supports both profiles. SQLite supports the Outbox profile.

## Installation boundary

Core includes Events, the SQL Outbox runtime, durable delivery/integration
state and Iggy Connector. Connector membership neither selects a delivery
profile nor ships, starts or connects to a broker. A new Core deployment
uses Outbox without requiring broker configuration or a broker executable.
An operator can configure an external broker or separately provision a
local broker, then explicitly request an Iggy delivery profile. Changing
the profile still requires the existing admission, recovery and drain
checks. Failure to start or reach the selected broker must never silently
redirect an admitted route to Outbox. Application code uses Events rather
than opening independent broker connections; compatibility schema and
recovery evidence remain available independently of the broker lifecycle.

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
- The shared owner-operation receipt ledger keeps its existing retention
  policy through an Events profile change. Iggy worker hosts invoke that
  ledger's bounded pruning without an Outbox worker.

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
This applies to first host startup as well. A combined host binds the route
before provisioning an initial tenant or SuperAdmin. An API-only host needs
the journal worker to bind the route before it can provision or serve traffic.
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

## Subscription identity and recovery

Events must distinguish a first subscription admission from recovery of an
already admitted subscription. The selected backend owns durable physical
subscription identity; the owner of the effect retains its completion
evidence. A process-local connector cache is not durable admission authority.

For standalone Iggy, the released generation-2 inventory remains the
authority for that generation. Generation-1 admission needs an explicit
durable binding of route, generation, topic, logical group and observed
physical group/partition identity before an admitted cursor can resume
delivery after a restart. This target contract is implemented for explicitly
enrolled pristine journals and for controlled historical adoption in the
supported owner composition. Initial preparation of an unbound checkpoint
is now mandatory before the first publisher binds its route. It must not
join groups, advance offsets or admit publication. The first binding retains
the real replication-slot ownership check and exact initial WAL floor.
The shared typed installer now carries explicit delivery intent and checks
it against the selected migration schema and admitted database writer.
It may use an already prepared Iggy target with open writer admission and
durable subscription evidence, but cannot yet orchestrate broker
provisioning or preparation. No installer path may silently fall back to
another writer. Already bound unregistered deployments still need mandatory
startup enforcement after controlled adoption.
Historical adoption must settle the existing route and persist the
observed acknowledged tails as recovery floors, not infer an unrecorded
original physical identity or establish a successor.
Do not infer a historical binding from a newly observed group name, current
offsets, or owner receipts that lack physical
group identity. A fresh subscription and adoption of existing history must
have distinct admission evidence. Existing deployments require an explicit
controlled adoption with owner and retained-history verification; missing
or contradictory evidence must refuse recovery. Ordinary reconnect must
never reset offsets, create a replacement for a known missing group, or
implicitly transfer obligations to another backend. A lost group requires
an explicitly admitted recovery or cutover.

Preserve the existing immutable successor inventory rather than duplicating
its authority in a second registry. Broker identity observations do not
replace a broker-issued lease or prove metadata-preserving restores safe.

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

For the reverse drain, stop new business commands and let delivery handlers
finish any work that publishes further events. The journal admission row
serializes closure with every transaction reserving an Iggy publication.
Closing admission emits a transactional heartbeat and records its WAL position
as the drain identity. The existing publisher stays active until the slot
confirms that position. The operator can reopen a pending drain by presenting
its exact identity while Iggy is still the selected writer. This lets handlers
finish work that requires another publication before a new drain is taken.
Outbox admission also requires confirmation from every required Iggy consumer
group through the drained route's broker tails. WAL confirmation alone leaves
the selected writer unchanged.

An installation that started with the standalone Iggy schema needs the Outbox
delivery schema before retirement. Apply the admitted provisioning phase under
writer quiescence, using the installed Iggy migration history as its prerequisite.
Keep the Iggy journal, broker completion evidence, owner receipts and receipt
policy through provisioning and retries. Complete provisioning before the
profile save can retire the journal.

Host authority finishes the original single-generation return through the
existing Events profile save. A released successor instead requires the
explicit offline Events operation, which reruns generation-aware owner, host
and neutral receipt settlement under the same transaction as the relay policy,
immutable retirement and profile write. It binds the exact committed transition
and both route identities, retains predecessor evidence, and cannot use an
earlier diagnostic report as authority. External participants remain stopped
through commit; this is not a distributed broker lease.
Global settlement and retirement coordination belong to Events, not to the
destination transport. The target must supply its actual execution-policy
admission and resume checks under the existing transaction fences. Events
persists the target's admitted profile together with immutable source
retirement. Target admission cannot be inferred from source settlement.
The released Iggy successor currently supports only an Outbox destination;
other destinations require implemented admission, subscription restoration
and delivery continuation contracts. Independent Module Build broker
consumption is not implicitly migrated to Outbox by this operation.

It verifies the mandatory host group, enabled owner groups, deployment-declared
external groups and any other registered groups on each journal topic. Group
offsets are read without changing membership or positions. A retention gap
blocks the switch. Owner completion evidence must account for every accepted
journal publication, including on currently empty partitions. After collecting
the broker proof, the host checks the Outbox drain and local-resume schema under
transaction locks. It binds the relay execution policy and commits immutable
retirement evidence and the desired Outbox profile in that transaction. A
retired journal remains closed and cannot be selected again. Another Iggy
activation after retirement requires a new journal generation and route.
After permanent successor retirement, an explicit bounded offline compaction
may fold canonical host completion rows into the existing publication
identities without loss of either hash, physical coordinate or route scope.
The immutable transition, release, retirement and publication identity remain;
a read-only projection preserves the full evidence shape. This is not
owner-operation or neutral poison receipt expiry, and active generations
cannot compact. The database must enforce exact transfer and atomic deletion.
Permanent event identities are not scoped to a delivery profile. Canonical
publication must reject a UUID reserved by the other backend's historical
identity ledger, when that ledger exists. This is a narrow read-only storage
witness, not a dependency on the other backend's runtime or source rows.
Outbox rechecks absence or exact retirement of any journal in the owner
transaction, and retirement freezes the entire checkpoint. A cross-profile
collision cannot be treated as an exact write-once replay without equivalent
semantic evidence. External provisioning/transition quiescence is still
required; application writes must use the canonical publication boundary.
Host and specialized journal consumers must also retain the admitted generation
and hold the maintenance fence during physical ACK or DLQ sends. The host
completion commit must precede ACK; re-admission closes the intervening
retirement window. Idle polling and owner-owned preparation do not hold the
journal fence, and owner effects still use their own admission and receipts.
This fence does not replace deployment quiescence or an external broker lease.

Independent processes sharing the writer database obtain the publisher from
Events and follow the admitted journal. Pause these writers before initializing
the checkpoint and restart them after the publisher admits the Iggy route.
This includes the build dispatcher, registry-only host, and separately deployed
Product service. For Product, also drain pending Index refreshes that depend on
historical Outbox causes before initializing the checkpoint. The Product Index
refresh cursor advances atomically with the typed Events publication.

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

- The reverse cutover server regression passed on PostgreSQL 16.13 with
  bundled and external Iggy 0.10.0. It checked missing consumer admission,
  rollback of failed and suppressed profile writes, safe retry, immutable
  journal retirement, and delivery through Outbox after restart without
  replaying an event already handled through Iggy.
- On `27125fe8f2`, the scoped pre-release batch passed 35 tests on SQLite,
  PostgreSQL 16.13 and Apache Iggy 0.10.0. It covered both standalone delivery
  profiles, both broker modes, durable Notifications and Product delivery,
  recovery and legacy queue settlement, and Pages visibility and search.
- The follow-up run on the working tree based on `27125fe8f2` passed the
  same 35 server, journal, Pages, and drain cases. Outbox ran on SQLite and
  PostgreSQL with Iggy stopped. Both Iggy modes delivered without
  `sys_events`. The journal resumed after restart, and Notifications and
  Product redelivery did not repeat the business effects checked by the fixtures.
  The legacy drain resumed after broker acknowledgement and a failed SQL
  settlement. A separate server/API replica run recorded one completion for a
  login committed while the journal worker was stopped and zero new Outbox rows.
- The expanded native Pages fixture read the directory after a channel change and
  unpublish, before any relay processing, and observed current owner state
  without a directory cache lookup. Pages Search reread the current document
  after a delayed unpublish arrived following republication. Blog and global
  Taxonomy tag fixtures verified ID-scoped refreshes and transaction rollback
  when publication fails. The Blog translation fixture verified the same
  post-ID routing.
- The fresh server and both browser clients passed the Events and Iggy Connector
  flow with a real broker. Both saved active Outbox without a restart request,
  enforced journal readiness, checked and saved external settings, and
  confirmed that switching the saved connector mode preserved those settings.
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
- A separate process-level run used a full server and an API-only replica
  against one PostgreSQL 16.13 primary and an external Apache Iggy 0.10.0.
  A fresh instance started in Outbox mode with the connector extension present
  in its manifest and the broker stopped.
  The legacy route rejected the profile update while a dispatched event still
  owed handler and cursor acknowledgements. After the legacy route drained, the
  operator saved standalone Iggy and the API-only host refused to start until
  the journal worker bound the new stream. PostgreSQL admitted one slot reader
  and the second worker failed startup. A login committed on the API replica
  while the worker was stopped. Restart delivered that event and recorded one
  handler completion without adding a `sys_events` row. Saving Outbox from the
  active Iggy profile was refused.
- A standalone module consumer test covers a failed handler that leaves the
  broker offset pending, then processes the event after reopening. Durable
  completion evidence prevents the same wire event from repeating effects
  when redelivered at a later offset.
- The server Notifications fixture exercised a PostgreSQL owner transaction,
  the standalone publisher, real bundled and external Iggy, and the
  Notifications intake decorator, with no `sys_events` table. It covered
  rollback, an unacknowledged delivery on downstream failure, retry without
  another inbox row, a typed event, and worker shutdown before broker close.
- The server runtime fixture starts standalone Iggy with either connector mode
  on a minimal PostgreSQL schema without `sys_events`. It initializes owner
  operation receipts and commits a receipt and journal event in one transaction.
  A retry replays the stored response, and the real broker acknowledges the
  handler's completion. The fixture starts no Outbox relay or retention worker.
  SQLite refuses this profile before starting either delivery path. The
  standalone Product fixture writes a pending Index refresh through the bound
  PostgreSQL journal without `sys_events`. The composed production installer
  still applies the historical migrations that create and reference that table.
- The Leptos admin passed 16 Events and Iggy Connector tests. Next.js passed
  17 tests of the same surfaces and the admin type check. The checks cover the
  profile choices, legacy profile display and bundled/external connector state.
- A Next.js browser run exercised the real GraphQL gateway and Iggy broker.
  The Events selector offered Outbox and Iggy and blocked saving Iggy before
  journal initialization. The inline and dedicated connector panels showed
  local-broker state and external connection fields. The authenticated operator
  checked and saved the external connection and reloaded the persisted settings.
  Selecting the local broker survived reload and preserved the external fields
  when the operator selected external mode again.
  A tenant session alone received a host authority refusal.
- Both browser clients saved the active Outbox profile without requiring a
  restart. The Leptos CSR build loaded the Events and dedicated connector
  pages against the same API. It enforced journal readiness, switched the
  inline connector between local and external views, and checked and saved the
  external connection on the dedicated page.
- A local server fixture compared the three active delivery paths on PostgreSQL
  16.13 and Iggy 0.10.0. Each run submitted 200 transactions with four in flight.
  Each transaction wrote a business row and an event. Timing stopped once the
  handler had seen all events and the profile's acknowledgements were recorded.
  Over three runs per profile on `27125fe8f2`, median time was 3.226 s for
  PostgreSQL Outbox, 1.510 s for bundled Iggy and 1.478 s for external Iggy
  (62, 132 and 135 events/s).
  The follow-up repeated three runs per profile on the working tree with the
  same workload and median times of 3.291 s, 1.579 s and 1.571 s
  (61, 127 and 127 events/s respectively).
  The fixture used the default Outbox polling interval of one second, default
  connector settings and a local broker. This measures that burst workload and
  does not establish sustained production throughput.

## Consequences

The Iggy profile depends on PostgreSQL logical replication and WAL retention
operability. Existing SQLite plus Iggy installations must drain their old
route and select Outbox or migrate to PostgreSQL before selecting the
standalone Iggy profile.
