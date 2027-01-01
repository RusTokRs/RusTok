# Crate API: rustok-events-module

## Public surface

### Primary Public Types
- `EventsModule`: Core runtime module implementing `RusToKModule` for event capabilities.

### Public modules
- `module`: Module definition and RusToKModule lifecycle trait implementation.

### Delivery profile ownership

`EventDeliveryProfile` is defined by Events, not server settings. `parse`
accepts only new `outbox` and `iggy` selections; `parse_persisted` also reads
the exact legacy `outbox_iggy` value for draining historical work. Serde
configuration continues to reject that historical choice.

`registry_database_transport` admits the writer for registry-only hosts;
`outbox_database_transport` requires the SQL writer for an explicit Outbox
runtime. Neither starts workers or silently switches an explicit Iggy
selection to Outbox. The host still admits the configured standalone Iggy
journal and composes workers; full backend build isolation remains open.

### Profile persistence and cutover

The `profile-read` feature exposes the `event_delivery_settings` model and
`desired_profile` without either backend. The `profile-control` feature
adds `save_profile` and both transport implementations. Events selects and executes the required
preflight and owns the private commit step. It preserves the
relay-policy/profile/journal/Outbox transaction fences and commits journal
retirement with the profile singleton, including the operator actor. Host
composition still supplies connector readiness, journal settings, the admitted
broker and consumer-group requirements through lazy host callbacks. Events
owns journal settings validation, checkpoint verification, reverse-cutover
Outbox drain admission and retirement-proof construction. Existing migration ownership is
unchanged. This feature intentionally includes both delivery implementations
for cross-backend cutover; independent publisher features do not enable it.
The server model path re-exports the owner entity for existing callers.

### Iggy publisher route admission

`admit_iggy_publisher_route` validates the exact configured journal/broker
route. Only a designated worker host may admit an unbound route, and only
with an empty dedicated stream across all canonical event topics. The
separate `check_iggy_publisher_readiness` requires a bound route and never
initializes it. Neither API starts delivery workers or owns connector
shutdown. `iggy-publisher` exposes these checks without enabling Outbox.

### Outbox operator boundary

DLQ administration is selected by the serving host through
`rustok-outbox-ports::OutboxDlqPort`; Events does not re-export the native
Outbox owner. The active writer profile remains the HTTP admission gate.

### SQL intake boundary

`OutboxIntakeSource` is available under `outbox-publisher`. It implements
`rustok_core::events::SqlEventIntakeSource`, selecting bounded committed rows
with caller-owned terminal-ID exclusions and retaining the source row lock in
the caller's transaction. It also exposes registration, historical receipt
backfill and transactional acknowledgement through the canonical Outbox ledger.
No Notifications schema or decoder is embedded in Events. Streaming delivery
uses the existing acknowledged envelope contract rather than SQL polling.

### Acknowledged local SQL delivery

`LocalEventDeliveryTransport::new(listener_bus)` composes the local Outbox target
before the host starts its dispatcher. Both root envelopes and roots carried in
`ContractEventEnvelope` await the canonical acknowledged listener registry;
sealed-family delivery preserves the existing matching-handler requirement.
An absent or stopped registry and handler failures propagate to the relay.
The ordinary memory transport remains best-effort. Events owns the existing
`event_local_delivery_metrics_snapshot` counter and failure diagnostics.
`RelayRuntimeConfig::new`, `verify_startup_route`, and `metrics` expose relay
configuration, startup admission and observation through Events.

### Delivery worker supervision

`iggy-worker` enables standalone Iggy journal publisher supervision and
per-topic module delivery without Outbox. `outbox-worker` enables SQL relay,
Outbox retention without Iggy. Both worker features enable shared
`receipt-retention`, which uses the existing receipt persistence library
without requiring the full SQL relay crate or a broker.
`profile-control` enables both worker features and the historical
Outbox-to-Iggy route. The host supplies
concrete configuration, decorated listeners and a stop watch, then owns
registration, joins and connector shutdown. Existing server module paths
re-export the same owner types. Workers use the shared `rustok-runtime`
shutdown admission/retry functions, and topic failure tests exercise the
same join observer as production. The relay owns admitted passes to completion,
retains panic evidence until the next admitted pass, and exposes its existing
restart metric. The historical service actor identity is preserved. No transport-specific worker is enabled
by publisher-only features. The current combined host still requires both
backends; single-backend host runtime and installation composition remain open.
The independent feature graph and its tests are not yet build-verified.

### SQL delivery policy

`RelayRetryPolicy`, `DlqSettings` and `OutboxRetentionSettings` are owned by
Events under `receipt-retention`. SQL-specific resolution requires
`outbox-worker`. The host's existing settings paths re-export
these types without changing their serialized field names or defaults.
Events resolves the relay execution configuration and validates bounded
retention separately for SQL delivery and for owner-operation receipts in
standalone Iggy. Receipt retention remains independent of event-row retention.
The shared storage crate is still linked for receipt persistence and its clock
fences; this does not install or prune `sys_events` on an Iggy-only database.

The `iggy-worker` feature exposes `event_dlq_duplicate_alert_observer::start`.
The host passes the admitted runtime and shutdown watch, retains the
returned handle and joins its task. Events resolves its own connector. Outbox and standalone
Iggy never resolve the connector for this historical physical DLQ observer.

### Delivery runtime composition

`EventRuntime` is the Events-owned runtime value, available with either
worker feature. Only compiled backend fields are present. Its readiness
check takes an explicit optional journal publisher with `iggy-worker` and
no publisher argument otherwise, never the server context.
`EventDeliveryProfile::worker_is_compiled` reports compile-time availability;
readiness fails closed for unsupported profiles and historical drains
without `profile-control`. Availability does not imply runtime admission. Events
constructs journal publishers and canonical journal module routes, local
SQL relays and historical broker-only relays with their matching module
consumer routes. The host supplies the database, admitted broker and effect
decorators; stable route identities remain unchanged. The host still
orchestrates preparation, shutdown fencing and publication of the runtime.
`journal_transport` is available with `iggy-publisher`, the canonical
`journal_module_delivery` constructor with `iggy-worker`, and
`verify_local_outbox_resume` with `outbox-worker`. SQL graph preparation requires the host-selected `OutboxRuntimeFactory` for local relay and retention; the Events graph does not construct the native local relay.
The local resume check shares the storage-level consumer-obligation query
with the historical Iggy cutover implementation; an Outbox-only worker can
reject outstanding obligations on another route without linking Iggy.
Conversely, `verify_outbox_drain_for_iggy` is available under `iggy-worker`
without linking the full SQL relay. It accepts a fresh database without an
Outbox queue, or verifies its actual drain using the shared storage-level
transaction fences, dispatch-attempt and consumer-acknowledgement predicates.
Existing reverse-cutover and retention paths reuse those predicates. Historical `OutboxHistoricalFactory`
requires `profile-control`, which also provides profile switching. The
current server still uses that combined feature.

### Specialized contract consumer boundary

Under `iggy-worker`, `EventRuntime` carries an opaque `IggyConsumerRuntime`
and exposes `EventRuntime::open_contract_consumer`. The runtime privately
retains the admitted broker connection; the server context publishes the
`EventRuntime`, never a raw `Arc<IggyTransport>`. Shutdown closes that
connection through `EventRuntime::shutdown_iggy` after consumer workers drain.

The returned Events-owned `ContractConsumer` retains the persistent cursor,
exact ACK authority, receive path, physical poison publication and cursor
shutdown. Server workers hold this opaque handle for task lifetime. Domain
processors receive cloneable `ContractEventDelivery` or typed decode failures;
they do not retain a cursor or invoke Iggy directly. Owners persist idempotent
terminal results and receipts, then invoke the supplied Events ACK or poison
publication capability. Social Graph checks its durable Index/DLQ receipt and
Outbox retention obligation before invoking ACK; raw poison is acknowledged
only after the neutral exact-byte receipt is durably published. Product Index
keeps its existing durable mutation/acknowledger boundary.

The native consumer and read-only offline observer contracts live in
`rustok-events-embedded`, with the exact sealed delivery types, generation
fences, persisted profile and owner settlement callbacks. The Events runtime
re-exports the existing types and wraps the read-only observer for global
release/retirement. Selecting the native consumer does not claim host worker
availability or permit profile mutation.

Independent broker consumers can resolve their admitted route with
`IggyConsumerRuntime::for_database` (`iggy-worker` + `profile-read`).
A bound journal has publisher-consistent precedence; missing or retired
journal state is not authority for a legacy cursor. Only the persisted
historical combined broker profile admits that path. For strict decoded
deliveries, `ContractConsumer::verify_published_delivery` checks the exact
publication before owner effects, and `acknowledge_published_delivery` retains
that fence through ACK. Any ACK error requires stopping the cursor; confirmed
ACK plus SQL cleanup failure is reported separately. These methods do not
replace raw/neutral poison recovery. Module Build uses this Events boundary
rather than owning Iggy cursor tokens or PostgreSQL journal transactions.

### Optional publisher composition

Select `outbox-publisher` or `iggy-publisher` to compile the corresponding
database backend. Neither is needed to register `EventsModule`. With either
feature, the crate exposes `runtime_publisher` for CLI calls,
`database_publisher` for independent processes, `database_transport` for
registry-only composition, and `DatabaseEventWriter` for owner transactions
without an injected publisher. The transaction writer resolves delivery on the
existing transaction connection. The database publisher/transport and writer
are implemented once in [`rustok-events-embedded`](embedded/README.md), the
native support package. They are re-exported by this runtime for compatibility.
Independent owner hosts select the native publisher package directly, without
linking the Events runtime or delivery workers.

With both features, the admitted journal takes precedence and an incomplete
Iggy binding fails closed. An Iggy-only build requires an admitted journal
and never selects Outbox. An Outbox-only build refuses a PostgreSQL database
with an initialized, unretired Iggy checkpoint, even before broker admission.

With `outbox-publisher`, `OutboxQueueObserver::for_transport` exposes the durable queue read side only
for an admitted Outbox publisher. This also covers a previously saved
Outbox-to-Iggy route during a controlled drain. The standalone Iggy journal
and in-memory transports do not expose this observer. A scrape reads the
full snapshot, the admin status reads only pending and failed counts, and
readiness reads only the oldest pending timestamp. The tenant operator view
uses `tenant_counters(tenant_id)`; the server exposes it to the native admin
through the read-only `rustok-api` diagnostics port after tenant authorization.
With `outbox-worker`, `EventRuntime::scrape_outbox_metrics` projects the
existing queue and relay Prometheus series without exposing the relay to the
host's metrics endpoint. An inactive transport contributes no series; an
unavailable admitted queue reports an unknown (`NaN`) backlog, not zero.

## Platform Capability Bindings
- Runtime module adapter for platform events capability.
- Core lifecycle integration with `rustok-core::module::RusToKModule`.

## Domain Collaborations
- Registers the required Events delivery capability and resolves the admitted publisher.
- Delegates concrete profile assembly and lifecycle to the host.
- Exposes alternative delivery backends through one Events boundary; business
  owners never select a transport. Future brokers require contract-compatible
  implementation and admission before becoming selectable.

## Minimum Contract Set

### Input DTOs/Commands
- `EventsModule`: Module descriptor for host module registry registration.

### Domain Invariants
- Module kind is `ModuleKind::Core`.
- The module manifest has no transport dependency. The host assembles the selected transport.
- Health status defers concrete readiness checks to server event runtime.

### Events / Outbox Side Effects
- Provides operator configuration for transactional event delivery.

### Errors / Failure Codes
- Lifecycle errors propagated via `rustok_core::Result`.


### Global offline journal preflight

The offline observer composes exact owner checks, neutral receipts and journal
settlement under one SQL transaction. Before committing the read-only
observation it re-observes both complete broker group inventories (bounded to
30 seconds under the fences), requires exact equality, then rechecks the
stopped slot and unchanged WAL boundary. Filtered profile visibility is not
admissible. This is still point-in-time evidence: external brokers and slots
are not reserved by SQL relation locks, and deployment quiescence is mandatory.

### Generation-bound journal host consumption

The standalone host consumer captures the active checkpoint generation before
joining its group, then checks the exact journal publication identity, route,
generation and canonical topic before effects or completion replay. Legacy
unscoped publication rows are accepted only in generation 1 and only with the
same semantic identity hash. The durable completion transaction reserves a
write-compatible completion relation lock before owner effects, excluding
offline global settlement, and shares the admission row fence with writers.
A closed admission still permits drain. Consumer roles need the privileges
for the admission row share lock and complete evidence visibility. No broker
ACK is sent on verification failure. Future transitions must acquire the
exclusive admission fence; the broker ACK remains outside the SQL commit.

The closed journal handover invokes each owner's explicit `commit_closed_on`
under the same fences after final broker observation. Unimplemented owner
handover refuses the transaction. Owner mutation, global observation and
checkpoint change commit or roll back together. Global maintenance runs
with transaction-local `row_security = off` to reject incomplete visibility.
This contract binds closed state only, not runtime activation.

Closed successor verification uses a distinct owner port `verify_closed_on`
and refuses missing implementations. It checks the committed transition
rather than treating an already retired predecessor as a fresh source.
The check remains diagnostic; successor activation is not implemented.

The operator-only first successor release reuses closed-state verification
and invokes every owner's `release_closed_on` in the same transaction before
opening journal write admission. Standalone contract cursor startup uses a
database-bound runtime and checks the released route and exact topic/group
inventory. Historical Outbox-backed cursors are unchanged. Runtime integration
verification remains required before production use.

The released-successor owner diagnostic uses `verify_released_on` with
sealed predecessor and pristine target boundaries and the current drained
target. Missing implementations fail closed. Owner fences precede the host
settlement check and remain held through final broker/WAL re-observation.
The result expressly does not attest global neutral receipt settlement or
authorize retirement.

`verify_successor_global_settlement` adds complete neutral receipt settlement
after owner verification and before profile/journal settlement under the same
transaction. Reused group names are exclusively current-generation receipt
scope, relying on the no-history target-group rule verified at release.
Old-only group coordinates are checked against sealed predecessor tails.
The result is read-only and explicitly does not authorize retirement.

`OfflineContractDrainObserver::retire_successor_to_outbox` reruns the same
global settlement under one PostgreSQL transaction, with explicit transition
and operator IDs and the configured Outbox relay policy. The immutable
retirement receipt and owner profile write/readback commit together. The
ordinary single-generation profile-save path cannot retire generation 2.
External quiescence remains mandatory, and runtime verification is pending.

`compact_retired_journal_completions` is a bounded offline operation requiring
persisted Outbox, the profile fence and the exact released transition ID. It
delegates lossless host evidence transfer to Iggy; no owner or neutral receipt
retention policy changes. It is not an active-generation cleanup operation.

Journal-backed `ContractConsumer` pins the admitted generation for its cursor.
Normal ACK, decode failure ACK and DLQ sends reacquire a short SQL maintenance
fence. Host delivery commits completion before reacquiring it for broker ACK.
No SQL transaction is held across idle polling or caller-owned effect preparation.
External broker administration and legacy Outbox/Iggy still require the
existing deployment quiescence contract.


## Native persistent subscription declarations

Native modules expose `RusToKModule::persistent_event_consumers` using the
transport-neutral `rustok_events::PersistentEventConsumerDeclaration`.
Events evaluates the declared enable flag and combines exact configured group
requirements with selected native owners. The registry supplies the identity;
duplicate native claims, unknown topics, and reserved host groups are rejected.
This does not create a broker group or start a consumer. Removed owner
subscriptions recorded in the first-generation journal inventory remain
retirement obligations; exact broker incarnation and drain checks still apply.
External or separately deployed consumers must declare their groups in deployment
configuration. Released successor generations continue to use their separately
admitted route inventory.

`OutboxRetentionRuntimeConfig` contains the selected `SharedOutboxRetentionPort`
and exact `OutboxRetentionConfig`; the supervisor consumes and validates the
portable `OutboxRetentionProjection`, with no native fallback. Receipt-only
maintenance retains its independent storage capability.

`RuntimePreparation`, profile reversal and offline successor retirement receive
the host-selected `RelayAdmissionBinding<DatabaseTransaction>`; Events owns
the transaction settlement and rejects absent or foreign admission evidence.

The host-selected historical route factory returns the broker-only relay and
module delivery authority bound to one physical broker and exact policy.
Events supervises selected cursor operations and closes mismatched cursor
evidence before returning failure; no native Outbox route fallback exists.

Iggy settings configuration/readiness selects
`rustok_iggy_connector_ports::IggyConnectorSettingsPort` at the host. The
Events control plane keeps installation, secret resolution and active-profile
policy, but imports no native connector settings store or probe. An absent
provider on an installed connector fails closed before secret/store/probe.

The selected neutral poison receipt protocol takes a
`&dyn rustok_iggy_connector_ports::ConsumerPoisonReceiptPort`. The host
composes the actual owner store, including the Social Graph physical-choice
guard, and passes the selected shared handle to the consumer. Events checks
the exact lookup and claim proofs, including absent results and retained
diagnostics, before authorizing broker publication or acknowledgement.

Poison inspection and the transaction-aware owner claim guard are imported
from `rustok_iggy_connector_ports`, not the Events facade. The host selects
the native count-only inspector and composes the owner guard with the
durable neutral store. Offline Connector verification remains separate.
