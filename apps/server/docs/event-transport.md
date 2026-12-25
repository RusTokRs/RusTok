# Event delivery in `apps/server`

Host bootstrap and request/provider publisher resolution explicitly construct
`TransactionalEventBus::new_strict` from the admitted Events transport.
Cargo's dev-only fallback feature cannot make those publishers accept a
nontransactional owner write. The selected transport, registry-only precedence,
read-only refusal before admission, and explicit outside-transaction
publication remain unchanged.

## Purpose

Events is the single required platform delivery capability. Domain publishers
use the injected transactional Events writer; independent writers resolve it
through `rustok-events-module`. Outbox and Iggy are alternative delivery
backends behind Events, not parallel publication paths. The host composes,
starts and drains the admitted route. Business consumers own their effects;
`rustok-events` owns typed contracts, not delivery. Future backends such as
RabbitMQ must integrate behind Events and satisfy its atomic publication,
acknowledgement, retry/replay, readiness and cutover contracts. RabbitMQ is
not currently implemented or selectable.

Current server builds still compile both backends. Events now prepares the
selected delivery graph and returns typed worker resources to the host;
mandatory Outbox installation and direct host dependencies remain open native
composition work. One active route is
not evidence of single-backend build isolation.
The profile is deployment-wide, never a tenant setting. See the
[Events adapter plan](../../../crates/modules/rustok-events-module/docs/implementation-plan.md).

The profile is persisted in `event_delivery_settings` and takes effect only at
the next controlled server restart. This deliberately prevents a live swap of
the event transport while an outbox relay is processing records. Repeated
or concurrent initialization reuses the already published delivery graph,
including its listener bus and selected transactional transport. Events owns
connector setup, configuration resolution, connection probes and unpublished
cleanup. The connector module owns persistence of its private settings table.
The host supplies database/deployment context, registered secret authority,
and the active runtime; it retains the registration fence and ordered shutdown
of the active connector. A stop before connection prevents setup, and a stop during setup or journal admission
prevents the host from starting delivery listeners on that unpublished graph.
A connection/topology/identity admission failure is not proof that its
unpublished resource was released. The connector reports a failed native
process cleanup separately from readiness failure; Events preserves that
evidence through the host's terminal shutdown fence. Failed or timed-out
compensation is never treated as a clean startup rejection.
The active profile is read from that graph; persisted desired state does
not replace it during bootstrap retries.
Independent database writer selection uses the Events resolver, which checks
for an admitted or incomplete Iggy journal before admitting Outbox. Transactional publishers read the
registered transport and reject writes before it is available. A registry-only
host registers the Events database writer without starting a relay or broker
consumer.

## Host boundary audit

Names of delivery profiles are part of the existing operator-facing
configuration contract; removing their names does not remove dependencies.
The host must not construct a connector or access backend-owned tables
directly. Connector configuration validation and upsert now live behind
Events, and the host's Flex, OAuth and settings operation receipts use Events'
shared receipt contract. Forum and Social Graph consume poison receipt
contracts through Events rather than connector-storage imports.

Events now owns profile-specific graph preparation, route verification and
compensating close; the host supplies a backend-neutral acknowledged-effect
decorator, admitted group declarations and publication fence. Events also owns worker requirements, startup order, retention and drain
inventory, with generic host publication/take and bounded join callbacks. The
host preserves dispatcher/forwarder drain ordering. Remaining native
composition work includes additional backend-specific observability and offline historical
cutover/group inventories. Schema readiness, module evidence and lag probes now
come from Events; module contract consumers admit a durable source capability
(Journal or HistoricalRelay) rather than branch on a broker profile. Events derives
route prerequisites from the immutable, validated manifest module selection;
registry-only hosts must also validate the database-resolved writer. An absent
connector reports inactive without querying its private table or secrets, and
operator mutations cannot probe or activate it. These are not yet generic backend extensions. The host still links the two implementations;
test fixtures intentionally exercise backend-specific migrations, replay and
failure cases. A new backend should require changes to Events and its
implementation, not to each host worker or domain service.

## Profiles

| Available profile | Delivery path |
| --- | --- |
| `outbox` | Events → database Outbox → local handlers |
| `iggy` | Events → PostgreSQL logical WAL → Iggy → acknowledged consumers |

Outbox is the default and runs without an Iggy broker. The server fails startup
if its selected broker route cannot initialize.

The [standalone Iggy profile](../../../DECISIONS/2026-12-03-separate-outbox-and-iggy-profiles.md)
is available in deployment configuration and Events for controlled activation.
Its first activation needs an idle PostgreSQL slot, a durable initial checkpoint
and a prepared immutable inventory on an empty, exclusively assigned Iggy
stream. Subsequent startups verify the existing slot against the saved checkpoint. The **Outbox → Iggy**
label remains visible only for a previously saved route during a controlled
drain. See the
[journal startup contract](../../../crates/modules/rustok-iggy/docs/README.md#postgresql-journal-startup).

Installer plans explicitly select `outbox` or `iggy`. Iggy install apply
requires the prepared PostgreSQL migration plan and a bound, open journal
with durable subscription evidence before owner schema or seed operations.
The setup wizard and CLI use the same selection contract. This verifies
database admission only; preparing the broker and starting the publisher
remain operator-controlled steps. See the
[installer boundary](../../../crates/utils/rustok-installer/docs/README.md#iggy-first-route-installation-boundary).

The standalone host worker entrypoints supervise the WAL publisher and the
module consumers separately. Consumer failure leaves the affected topic
unready while its acknowledged offset is pending. The worker reopens its
cursor and retries that delivery. Publisher recovery reopens the admitted
PostgreSQL slot independently. Both paths share the Events-owned retry
admission: if stop arrives or the stop watch closes during a reopen, the
unpublished replacement is closed before returning, without entering the
delivery loop or restoring readiness. The publisher's previous run/close
failure remains a drain failure until a replacement is actually admitted.
A failed replacement close retains both errors when applicable. During
shutdown the host signals both workers and joins them before closing their
shared connector. No checkpoint or offset is reset.

## Operator workflow

1. Open **Events** in the administration interface.
2. Select **Outbox** or **Iggy**.
3. For **Iggy**, prepare the PostgreSQL journal and use the embedded Iggy
   Connector panel. Enable the optional bundled broker when its artifact is
   installed, or enter the external address and port, username, TLS settings
   and password secret reference. Check and save the connector settings before
   saving the delivery profile. An active Iggy installation needs a reverse
   cutover before switching to Outbox.
4. Save the desired profile and perform a controlled server restart.
5. Confirm the active profile and delivery route in Events. Both admin clients
   show the admitted route's readiness, separate from the saved profile and
   the prerequisites for activating Iggy. This checks the publication path,
   not consumer progress; an uninitialized host reports no observation.
   The Outbox tenant page only shows SQL relay counters, and explains when
   that relay is inactive instead of showing an error or zero counts.
   The Outbox dead-letter list and replay API still return `404 outbox_inactive`
   without the SQL relay. These counters and actions are not Events-wide.

The connector accepts a resolver and key for the password. It resolves the
password inside the server process.

## Deployment configuration

Bootstrap defaults and Iggy deployment details are under
`settings.rustok.events`:

```yaml
settings:
  rustok:
    events:
      delivery_profile: outbox
      relay_interval_ms: 1000
      iggy:
        mode: external # bundled or external
        external:
          addresses: ["iggy.example.net:8090"]
          protocol: tcp
          username: "iggy"
          password: "${IGGY_PASSWORD}"
```

`RUSTOK_EVENT_DELIVERY_PROFILE` may provide the bootstrap profile using
`outbox` or `iggy`. These are also the only values accepted by YAML and
the Events profile API. The persisted global setting has priority at startup.

A previously persisted `outbox_iggy` remains readable only to drain its
already pinned work; it is not a selectable profile. Remove the obsolete
value from deployment configuration before upgrading a host with a saved
route; the saved row still controls startup. If an old deployment selected
this route only through YAML or an environment variable, pause
business writes and finish its documented drain on the previous release
before upgrading. Do not replace the old setting with another route while
it still has work to acknowledge.

The Iggy profile uses Iggy Connector. Connector placement is not an Events
profile. The connector's `external` option requires a TCP endpoint, a
username, and a password secret reference. The reference is persisted as
resolver/key metadata; the value is resolved through `rustok-secrets` only inside the server process.
`bundled` starts the module-installed native `iggy-server` on loopback with
durable data storage. Iggy upstream does not support Windows server hosts, so
Windows must use an external Iggy deployment. See the
[Iggy integration reference](../../../docs/references/iggy/README.md).

For `iggy`, configure `settings.rustok.events.iggy_journal` with the
replication connection to the same writer primary. The password remains in
the named environment variable. TLS verifies the certificate and hostname
by default. The optional `tls_ca_file` selects the CA file. Set
`disable_tls` only for an isolated local fixture or a trusted Unix socket.

```yaml
delivery_profile: iggy
iggy_journal:
  host: postgres.internal
  port: 5432
  database: rustok
  user: rustok_replication
  password_env: RUSTOK_JOURNAL_REPLICATION_PASSWORD
  slot: rustok_events
  publication: rustok_events_pub
```

Pause business writes on every replica and independent owner process before
initialization. Leave the old relay and consumers running until the preflight
passes, then stop them. Keep the write pause through profile save and restart.
The operator may use a private API-only host for the profile save while public
traffic is paused. Saving standalone Iggy checks the configured slot, checkpoint
and Outbox obligations. Startup checks the drain again and verifies the live
replication connection and broker route. Use a fresh Iggy stream for the first
journal activation and retain the drained legacy stream and its receipts. Start
the journal worker host before API-only hosts, and use external Iggy for split
deployments. Resume traffic after the replicas using the new profile are ready.
PostgreSQL permits one active publisher per journal slot.

A registry-only host starts neither a publisher nor a consumer. It follows
the writer admitted by the shared database, including a bound Iggy journal
when the registry host's local default is Outbox. If the saved or bootstrap
profile selects Iggy and no journal route has been admitted, registry startup
fails rather than selecting Outbox. Start the Iggy worker first, then restart
the registry host with the other writers.

### Return to Outbox

Provision the Outbox schema before returning. Pause deployment-wide business
ingress and changes to the Iggy broker topology, including consumer-group
creation, deletion and offset resets. Let consumers finish work that publishes
follow-up events before closing journal admission. The original publisher and
consumers can keep running while they drain. Use the
[journal drain commands](../../../crates/modules/rustok-iggy/docs/README.md#reverse-drain-boundary)
to close admission and check WAL progress. Cancel the exact pending drain if
a handler still needs to publish a follow-up, let it finish, and take a new
boundary.

Declare separately hosted required groups in `iggy_journal.required_consumer_groups`
on the host used to save the profile. Each key is a broker topic and each value
lists its required group names. For example, declare the build dispatcher when
the journal delivered work to `module-build`.

```yaml
iggy_journal:
  required_consumer_groups:
    module-build:
      - rustok-module-build-dispatcher
```

After WAL confirmation and broker acknowledgement, select Outbox and save on
the active Iggy host. The save checks the mandatory host group, enabled owner
groups, declared groups and every group still registered on the journal topics.
It also checks retained history and durable host completion receipts. A gap
requires reconciliation before the save can admit Outbox. The retirement receipt
and desired profile commit in one PostgreSQL transaction. Before restarting,
disable the Iggy-only worker flags that were enabled for the drained route
(`RUSTOK_FORUM_SEARCH_CONTRACT_CONSUMER_ENABLED`,
`RUSTOK_PRODUCT_INDEX_REFRESH_CONSUMER_ENABLED`, and
`RUSTOK_SOCIAL_GRAPH_INDEX_CONSUMER_ENABLED`). Those workers require an Iggy
profile at startup. Restart the host and independent writers against the
saved Outbox profile before resuming ingress.
Keep the retired checkpoint and completion evidence. A later activation of Iggy
requires a new journal generation and broker route.

## Runtime path

Business modules publish through `TransactionalEventBus`. Both profiles use
a transactional outbox **pattern**: the event is captured durably in the
transaction that owns the business change, then forwarded asynchronously.
The SQL Outbox relay uses `sys_events`. The Iggy route uses PostgreSQL's
transactional logical journal, then forwards committed WAL messages to Iggy;
Iggy itself is not called inside the business transaction. This route does not
write `sys_events` and does not start a SQL Outbox relay or retention worker.
`eventDeliveryConfiguration.activeRouteReady` validates the admitted Iggy
journal and broker route. `eventsStatus` SQL relay counters remain absent for
Iggy: PostgreSQL WAL and broker consumer positions are not tenant queue counts.

The Events module manifest is independent of the selected transport. GraphQL
module lifecycle commands and REST and GraphQL artifact security commands use
the host-selected writer in their owner transactions.

- In `outbox`, the relay awaits registered local handlers before completing the
  Outbox row.
- In `outbox_iggy`, the relay records Iggy acceptance. The independent broker
  consumer awaits local effects and records its completion separately. A
  handler failure leaves the broker delivery pending for retry.

The optional Forum Search, Product Index refresh, and Social Graph Index
workers obtain opaque persistent consumer handles from Events when enabled. They accept the
`iggy` and transitional `outbox_iggy` profiles and settle results through owner
persistence and broker offsets. Social Graph also settles its exact Outbox
retention obligations when consuming the transitional route.

On worker hosts, Events checks the Iggy consumer whenever the selected profile
requires Iggy. Outbox relay admission and its required-worker readiness
inventory follow the selected profile, not the presence of a configuration.
Outbox and the historical drain require a relay; standalone Iggy prohibits
one. A missing or unexpected relay configuration refuses startup before
starting any delivery worker. In `outbox_iggy`, the consumer opens its
cursors before the relay starts. Repeated startup checks the Iggy worker even while the relay is
running. During shutdown both workers drain before the dispatcher and broker
close. If a topic is waiting to reopen its cursor on a delivery error when
shutdown arrives, the topic reports the most recent cursor close result. A
failed close without a replacement cursor makes the runtime drain incomplete;
a clean close still permits graceful shutdown. Broker offsets and replay
obligations are unchanged.

If a topic task panics or is unexpectedly cancelled, Iggy delivery becomes
unready and the failure remains visible at shutdown. Healthy topic tasks
keep their existing cursor ownership and are drained on host shutdown rather
than being aborted with the failed task. Incident recovery for the failed
topic requires a controlled worker restart; no offset is skipped.

Forum Search, Product Index refresh and Social Graph Index use the Events-owned
receive admission gate. The host waits for each admitted operation before
closing its cursor; a cursor close error is a failed runtime drain, not a
successful task join. Events also owns cursor finalization for these consumers.
Explicit stop and terminal processing failure remain distinct through cursor
close; a failed receive, exhausted retry, or unresolved poison remains a failed
worker even when closing the cursor succeeds. A secondary close failure cannot
hide the primary failure. This does not change their ACK, retry or poison
policies. Events admits specialized consumer opening against shutdown, settles
admitted setup without cancellation, and closes unpublished cursors if stop
arrives during opening. Open and cleanup errors remain visible to startup.
The host retains the final registration fence; a close failure during either
unpublished cleanup path is recorded as incomplete shutdown. Social Graph
still owns legacy Outbox obligation registration and backfill. Source
regression tests for cursor opening and finalization are authored, not run.

The three specialized workers share the Events-owned validated attempt
budget, exponential backoff and idle-poll bounds. Product Index still uses the
relay limit only; Forum Search and Social Graph use the DLQ limit when enabled.
Product Index retries owner refresh persistence until it succeeds, then retries
only acknowledgement of the original Events delivery. An ACK failure never
reloads the source or reapplies a successful projection within that delivery
attempt sequence. The ACK stage inherits the remaining relay attempt budget;
exhaustion leaves the cursor pending for broker redelivery and reports the ACK
failure separately from processing failure. Forum Search and Social Graph
retain their stage-specific retryability, poison recovery and ACK ordering.
The host retains its existing environment names, parsing rules and interruptible
retry waits. Retry policy and remaining ACK-budget regressions are authored,
not run.

Forum Search, Product Index, and Social Graph receive opaque contract
deliveries from Events. The host opens the Social Graph group through
`EventRuntime::open_contract_consumer` only after owner-specific retention
preparation, then keeps the opaque `ContractConsumer` in the server worker;
it is never attached to the domain processor. Events retains the exact broker
ACK authority, cursor and physical poison send. Social Graph retains projection,
idempotency and terminal receipts, and invokes Events-supplied ACK/publication
callbacks only after durable result checks. The event factory installs a
private `IggyConsumerRuntime` in `EventRuntime`; no raw `Arc<IggyTransport>`
is published in `ServerRuntimeContext`. Shutdown closes the connector through
`EventRuntime` after workers drain.

Settings and runtime locations:

- bootstrap settings: `apps/server/src/common/settings.rs`
- global profile storage and validation:
  `apps/server/src/services/event_delivery_settings_service.rs`
- connector-owned settings and readiness:
  `crates/modules/rustok-iggy-connector` with the server adapter in
  `apps/server/src/services/iggy_connector_settings_service.rs`
- transport assembly: `apps/server/src/services/event_transport_factory.rs`
- REST DLQ route/authority adapter: `apps/server/src/controllers/admin_events.rs`;
  owner listing and audited replay: `crates/modules/rustok-outbox/src/dlq.rs` through Events.
- local SQL acknowledgement target and relay supervision: `crates/modules/rustok-events-module/src/local_delivery.rs` and `outbox_relay_worker.rs`
- GraphQL control plane: `apps/server/src/graphql/settings/`

## Retention boundary

Owner-operation receipt retention applies in either delivery profile. The
Iggy worker host runs `owner_receipt_retention` against the shared SQL
ledger using `events.outbox_retention.enabled`, `receipt_retention_days`,
`batch_size`, and `interval_seconds`. Set `receipt_retention_days` to `0`
to bind indefinite retention. Only terminal receipts older than the bound
window can be removed. A retry after pruning can run the operation again.

Outbox retention removes eligible delivered rows outside its configured window
(30 days by default). Consumers register their required event types and write
acknowledgements in the generic Outbox ledger. The Notifications Outbox worker
registers its requirements and backfills terminal receipts before retention
starts. Its inbox or rejection and Outbox acknowledgement commit together.

Standalone Iggy uses broker offsets and durable completion evidence. Persistent
group cursors reject a changed or unobservable admitted topic incarnation
before exposing polled bytes or committing an ACK; restart/reconcile rather
than reusing an invalidated cursor. This does not authorize deleting physical
completions: broker restores, cursor resets and source recreation remain
separate operator-controlled risks. Social Graph Index startup pins its
physical receipt namespace to the observed Events route. Stop all older
workers before deployment. If this group already contains unbound owner DLQ,
neutral poison or physical completion rows, keep the worker stopped until
independent historical provenance has been established. Use the owner
[offline adoption procedure](../../../crates/modules/rustok-social-graph/README.md#offline-legacy-physical-route-adoption)
only for a verified single historical route; its operator attestation and
evidence digest do not prove global quiescence or broker provenance.
Do not delete receipts or reset offsets to bypass admission. A changed
route is also rejected; adoption cannot change a binding. The owner
[route intake admission commands](../../../crates/modules/rustok-social-graph/README.md#physical-route-intake-admission)
support status, durable pause and same-route resume. Workers check their
captured generation before and after opening/polling the cursor. Pause
blocks new intake, not settlement of already admitted work or a blocked
poll; explicitly stop every old host and verify broker membership and drain.
Resume requires a newly admitted worker generation. The owner
[SQL drain preflight](../../../crates/modules/rustok-social-graph/README.md#old-route-drain-preflight-sql-component)
checks the paused generation and poison settlements, plus the global Outbox
drain for the historical Outbox profile. Events separately exposes strict
paused broker drain. Neither component certifies the other or the standalone
journal boundary. The owner now exposes a coordinated drain observation
API using the Events offline broker observer and source-specific settlement
checks under SQL locks. The owner CLI supports record/show/revalidate for
one paused generation using the persisted profile and exact historical
Iggy settings. It never launches or modifies the broker. See the owner
[coordinated drain procedure](../../../crates/modules/rustok-social-graph/README.md#coordinated-durable-drain-observation-owner-api).
Continued quiescence and commit-time revalidation remain required; there
is no transition authority yet.
Before switching, drain work on the route that originally accepted it, including
delivery obligations and recoverable failures. The Outbox service's
[`--check-drained` preflight](../../../crates/modules/rustok-outbox/docs/README.md#durable-consumer-retention-contract)
also rejects fresh pending events and reports an event blocking the transition.

For the first standalone Iggy cutover, pause old event writers, finish the
old route's consumer obligations and run this preflight before initializing
the new journal. Preserve the old rows and receipts for retention. Run
[`rustok-iggy-journal initialize-checkpoint`](../../../crates/modules/rustok-iggy/docs/README.md#initialize-the-first-checkpoint)
against the writer's primary while event writes are paused. The command
prepares the PostgreSQL boundary. Before starting the worker, provision
the broker topology and all required groups, then run
[`prepare-initial-subscriptions`](../../../crates/modules/rustok-iggy/docs/README.md#prepare-initial-subscriptions-before-publisher-startup).
Include enabled Product Index, Forum Search and Social Graph workers where
applicable, plus independently configured groups (including Module Build
when deployed). The host uses the same owner inventory for first admission
and reverse retirement. The first publisher refuses a missing or changed
prepared inventory rather than joining/creating groups, and binds only
while holding the verified replication slot at the untouched WAL floor.
Preparation does not bind or admit new writes. Host activation still
requires the selected writer, publisher and consumers to start together.
Already bound unregistered installations still require a separate adoption
rollout; this gate is mandatory for new first bindings only.

## Module-owned listeners

Modules publish their event handlers through
`RusToKModule::register_event_listeners(...)`. The host collects and registers
them into one shared dispatcher. Cron jobs and other long-running maintenance
workers are separate runtime paths.

Worker hosts keep the dispatcher and its listener registry active even when the
composed module set has no handlers. An explicit empty registry lets remote-only
sealed event families reach the configured broker while required local families
still fail closed. It also lets the single-node outbox target distinguish an
intentionally empty registry from an uninitialized dispatcher, so root events
without a matching local handler can be acknowledged without a broadcast receiver.
The canonical Core dispatcher closes direct delivery admission on stop and
joins outstanding acknowledged root/sealed delivery guards, not only its
broadcast dispatch tasks. A closed binding cannot be replaced while these
guards are held, including cancellation cleanup of spawned root handlers.
A delivery racing closure retains the original Outbox identity for retry.
The host's existing bounded forced-abort fallback remains; independent
publisher cancellation is not guaranteed by dispatcher abort. Source regressions unrun.


Broadcast dispatch remains best-effort. The Core dispatcher releases admitted
broadcast slots through a shared RAII guard, even on predicate/handler panic
or pre-poll cancellation. A child panic is retained across dispatches and
propagated through the dispatcher join after admitted peers have drained;
host shutdown therefore records it as incomplete. This does not promise
delivery of unread broadcast messages or durable replay. Regressions unrun.

Acknowledged root/sealed callback panics return delivery errors rather than
unwinding the relay pass. No inline panic retry is added; the original row
follows existing durable retry/DLQ rules. Concurrent root delivery waits
for admitted peers before returning failure. Sealed preflight refuses a
panicking predicate even after an earlier match. Source regressions unrun.

## Event forwarder reliability

The in-process outbound bus forwards to the same Events transport as the
transactional publisher. It accepts publications after the selected writer is
registered and the forwarder subscribes. It retries the exact same envelope
with bounded exponential delay until the transport accepts it. Outbox
deduplicates root envelopes by ID and verifies that the retry matches the stored
envelope. Acknowledgement from the local bus means the envelope was queued in
this process. Use a transactional publisher when a business write and its event
must commit together.

A hard admission bound is always installed at the broadcast channel capacity,
even when `events.backpressure.enabled = false`. Disabling that option only
disables the configurable early warning/critical thresholds; it never permits
Tokio's broadcast ring to overwrite an event that the publisher was told it
accepted. When enabled, the configured queue depth is capped at the ring
capacity. Permits are released after persistence, for explicitly reported
lagged messages, and when queued messages are discarded during task teardown.
Core serializes owner-checked slot release with primary/fallback ownership
changes; a stale consumer cannot decrement depth after the successor claims
ownership. Batched lag release uses one saturating atomic update. This is
release-authority fencing, not a replay or per-envelope handoff protocol.
The outbound bus additionally requires a primary subscription from construction.
The listener bus remains separate and best-effort broadcast semantics are unchanged.
Primary subscription and send admission share a synchronous gate; observers alone
cannot accept a publication. The forwarder closes that gate before checking its
shutdown tail, and teardown records unread loss and releases exactly that tail.
Replacement is refused until the previous claim and its in-flight slot guards
are gone. A new receiver begins at a clean subscription boundary rather than
inheriting historical reservations. Source regressions unrun.
A defensive lag observation records monotonic runtime shutdown failure evidence
before releasing permits. Successfully persisting the remaining tail does not
erase the lost prefix. Unexpected supervisor unwinds outside the per-envelope
transport retry boundary likewise record possible loss, as does replacing a
terminated forwarder. The same receiver is retained through restart and a final
drain is attempted; a second unwind during that drain reaches the host joiner.
Transport errors and panics inside the per-envelope retry boundary continue
retrying the original identity and do not by themselves mark a loss.
Repeated runtime drains preserve the recorded failure even after the queue
is empty. Source regressions cover live and shutdown lag paths; unrun.

The receiver is subscribed before `event_bus_from_context` returns the bus to
publishers, avoiding a first-publish startup race. Graceful shutdown is
two-phase: the global stop signal first quiesces and joins producers; only
after the other registered worker drains complete does the server signal the
forwarder to drain its remaining accepted events. The server allows up to
30 seconds for this final drain before a forced abort.

This bridge is still process-local until the first outbox insert. A process
crash or forced abort before persistence can lose an in-memory publication;
business mutations that require atomic state/event durability must publish
through `TransactionalEventBus`, not this compatibility bridge.


The event forwarder is included in worker readiness once it has been started.
A terminated supervisor therefore cannot leave the host reporting ready while
the in-memory-to-outbox bridge is absent.

The Social Graph physical cursor group is carried by owner preparation and is
not the logical Outbox retention identity. Existing deployments still select
the original group. Do not manually provision a replacement runtime group or
reset offsets to simulate a namespace transition; activation remains gated on
a durable transition protocol.

The Social Graph owner CLI also supports durable successor reservation and
inspection after old-route drain revalidation. See the owner
[successor reservation procedure](../../../crates/modules/rustok-social-graph/README.md#durable-successor-reservation).
This records an intended target fingerprint and reserves a unique SQL
namespace, not a broker group or an active cursor. Existing runtime selection
remains unchanged until target readiness and atomic activation are implemented.

The owner CLI supports [pristine target admission](../../../crates/modules/rustok-social-graph/README.md#pristine-target-admission)
using separate historical and target Iggy configurations. The target must
already have the reserved idle group and an empty domain topic, with no
stored offsets. The operation never initializes or resets offsets. The saved
evidence is not authorization to switch publishers or activate the cursor.

The Social Graph owner has an internal atomic closed namespace handover API.
The old namespace becomes retired and the successor is bound but closed;
status distinguishes this state from an ordinary pause. The API is not yet
an operator transition procedure: publisher/journal source rebinding and
successor runtime admission remain pending. Do not invoke it in a serving
deployment or attempt to reopen either namespace manually.

Standalone Iggy publisher rebind is global, not an owner-local operation.
Events exposes a read-only journal-wide preflight for both broker routes
and explicit deployment group inventories, including the canonical host
consumer, global neutral receipt history and WAL/host completion settlement.
It rejects unacknowledged or uncovered neutral history and target reuse of
any group with neutral receipts. There is no operator source-release
command or checkpoint mutation yet; every owner must be coordinated.

Forum Search owner preflight now compares the Forum revision counter/ledger
and Search projection checkpoints using a shared maintenance transaction.
It rejects gaps, missing or extra checkpoints, mismatched event identities
and unresolved inbox work. It does not create an owner route binding or
activate a group. The server adapter is composed with Social Graph and Module Build by the
offline global preflight below; checkpoint mutation and source release remain
intentionally unavailable.

### Offline global journal rebind preflight

On a build containing both Forum and Social Graph, stop all publishers,
consumers, dispatchers and competing maintenance operations on both routes,
close journal admission, drain the old WAL and prepare the Social Graph
successor using its owner CLI. Use the writer PostgreSQL URL with complete
owner visibility in `RUSTOK_JOURNAL_PREFLIGHT_DATABASE_URL`. Run:

```sh
rustok-server verify-journal-rebind manifest.json --attest-offline
```

The manifest is a regular JSON file up to 1 MiB. It contains `old_route`,
`target_route` (exact broker route fingerprints), `old_config` and
`target_config` (the existing IggyConfig JSON objects),
`old_required_groups` and `target_required_groups` (complete topic-to-group
maps, excluding the implicit journal host group; duplicate topic keys, duplicate
group names within a topic and empty group lists are invalid),
and `module_build_max_rows` (1..=1,000,000). This is an explicit total
owner settlement budget, not a page size. Module Build scans the full ledger
in 256-row pages under one retained write fence; budget overflow or invalid
or unresolved evidence refuses settlement. Reserve offline time for the
whole scan; the separate diagnostic limit remains 4096. The byte limit is checked again on the
actual file contents before JSON decoding. Both inventories must contain the canonical Forum Search and
Module Build groups, plus the original Social Graph group on the old route
and the durable reserved successor on the target. Other owner groups cannot
pass until a corresponding verified owner adapter exists. The broker must
be preprovisioned; the command does not create groups or reset offsets.
Keep manifest credentials private.

Events runs the existing exact inventory, owner, global neutral receipt,
WAL and host completion checks in one maintenance transaction. The global
check requires exact equality of the stopped slot's confirmed and admitted
LSNs (no same-route replay window). It rejects filtered journal/profile
visibility, re-observes both entire broker group inventories under SQL
fences with a 30-second timeout, then checks the unchanged stopped WAL
boundary again. Any drift or timeout refuses preflight. Module Build
uses its transaction-bound global settlement fence, with no claim tokens
exposed. The canonical group may be reused on a pristine target only when
the global neutral receipt history permits reuse. The JSON output is
point-in-time diagnostic evidence, not a durable transition receipt or
authorization to rebind the checkpoint, release the source, or start
successor runtimes. No HTTP server or workers are started. The command
refuses missing owner features; all operators must keep the deployment
offline after observation. Source regressions authored, unrun.

### Durable offline observation (not source release)

After applying the journal observation migration, the operator may explicitly
record a fresh preflight instead of only printing it:

```sh
rustok-server record-journal-rebind manifest.json <observation-uuid> <operator-uuid> --attest-offline
```

The IDs are non-nil UUIDs selected by the operator. The command repeats the
whole preflight; it does not import previously printed JSON. Under the same
owner, neutral and journal fences it stores the versioned route, WAL, broker
boundary and owner-pair observation in `iggy_journal_rebind_observations`.
Identical retries of the same ID and operator must pass a fresh preflight;
changed evidence or another operator conflicts. A new observation needs a new
ID. UPDATE, DELETE, TRUNCATE and rollback of nonempty history are refused.
The operator UUID is an offline attribution, not an authenticated principal.
The result explicitly reports `authorizes_rebind: false`. A retained record
can become stale immediately after commit and is never runtime authority.
If observer shutdown or output delivery fails after commit, retry with the
same ID and freshly verify the evidence; do not infer that no record exists.
No broker offsets, checkpoint, or admission state are changed.

Global rebind preflight also requires an exact first-generation host publication
inventory: no missing or orphan host completion, duplicate event across topics,
shared physical completion coordinate, or other route/group completion history.
This intentionally refuses mixed-generation histories until the publication
owner has a durable generation-aware settlement floor. The current opaque
publication hash is not a broker payload hash and cannot establish topic
provenance. Observations still do not authorize changing the checkpoint.

New journal publications now persist their immutable generation, route and topic
in the existing publication ledger, retaining globally unique event IDs. Apply
the publication-scope migration with all journal writers stopped; old binaries
cannot append new unscoped rows afterward. Legacy records stay unscoped and
remain subject to the exact first-generation inventory check. The global
preflight additionally checks scoped topic/route against host completion.
Generation advancement and successor runtime admission remain unavailable.

The standalone host consumer now refuses unknown publication IDs, conflicting
semantic payloads and mismatched route/generation/topic before invoking any
handler or acknowledging broker delivery. Existing unscoped publications can
only be consumed in generation 1 with an exact semantic digest. The consumer
requires the publication-scope migration and admission row lock privileges.
The SQL fence does not encompass the subsequent broker ACK; external worker
quiescence is still mandatory before a route transition.

### Atomic closed first journal handover

**Maintenance only; do not run on a deployment that must resume service.**
After all migrations and full binary upgrades, the explicit command
`rustok-server commit-closed-journal-rebind manifest.json <observation-uuid> <operator-uuid> --attest-offline`
repeats the complete preflight and commits the first generation change
(1 to 2), immutable observation and closed transition in one SQL transaction.
The admitted LSN is unchanged. The retained transition references the closed
admission marker, preventing its removal, and records the exact replay floor.
Publisher startup participates in the checkpoint relation fence.
Generation 2 refuses publisher and host consumer startup; normal cancel-drain
cannot reopen it. Owner namespace activation is not performed. All external
workers and administrators must remain stopped. There is no activation or
reverse command in this release. If output/observer shutdown fails after
commit, inspect the checkpoint and immutable transition before taking further
action; do not retry as if it were an uncommitted observation. The server
reports a confirmed observation, closed handover or successor release
separately from a subsequent observer shutdown failure, including failures
from both observers. Successor diagnostics and retirement also retain the
primary failure if closing the target observer fails. If retirement committed
but shutdown failed, inspect the persisted Outbox profile before retrying.
A read-only diagnostic never claims a committed mutation.
The scoped source regressions for these operator outcomes have not been run.

#### Owner-coordinated closed handover

The closed journal command now also commits the Social Graph predecessor
retirement and successor binding at closed owner admission generation 1 in
the same maintenance transaction. It revalidates the stored exact owner
drain evidence (both broker boundary and SQL source evidence). Forum Search
and Module Build explicitly recheck their settled owner ledgers while
retaining the canonical groups. Any owner without a closed-handover
implementation refuses the whole transaction. Global maintenance disables
RLS filtering locally (roles that cannot see all rows fail, not silently
filter). No owner or host runtime is opened by this operation. A journal
transition committed by an earlier binary without the Social Graph binding
requires explicit reconciliation; do not synthesize a missing owner
transition or manually reopen admission.

### Closed successor verification

After a closed first handover, with all external participants still stopped,
`rustok-server verify-closed-journal-successor manifest.json --attest-offline`
checks the immutable transition, exact stopped slot and replay floor, both
broker inventories, owner pairs, Social Graph retired/closed namespace
binding and operator, Forum Search and Module Build ledgers, neutral receipt
history and historical host completions. It compares the fresh observations
against the saved transition and repeats broker observation under the SQL
fences. Missing owner verification refuses the command. It does not reopen
admission or change any owner state. Output explicitly reports
`successor_activation_admitted: false`. External quiescence remains a
mandatory operator prerequisite; these checks do not reserve broker state.

The journal publisher now checks the committed publication identity, slot PID,
route and generation before broker send, and rejects event transactions at
or below the captured replay floor. Heartbeats and checkpoint updates retain
the same generation guard. Generation 2 is still closed; the immutable
transition's replay floor is a prerequisite to its eventual runtime admission,
not an activation permission.

The independent Module Build dispatcher now checks the active journal route
and generation before joining its broker group, then checks the original
publication before exposing a delivery and again before ACK. Historical
Outbox-backed operation is unchanged. External quiescence is still required:
the short SQL checks do not encompass the remote build or broker ACK.
The journal publisher uses a write-compatible checkpoint relation fence
during broker send so it actually conflicts with the offline SHARE fence.

Standalone Social Graph startup now resolves the durable selected namespace
once through its owner store, admits that exact group and carries its
admission generation into consumer preparation. Existing pre/post cursor
and delivery checks use the same prepared group. A closed successor is
refused without falling back to the retired predecessor. The historical
Outbox-backed path remains pinned to the original logical obligation.
This wiring does not itself authorize successor release.

### First successor release

After full binary and migration upgrade, and while all external participants
remain stopped, the explicit offline operator command
`rustok-server release-closed-journal-successor manifest.json <transition-observation-uuid> <release-operator-uuid> --attest-offline`
revalidates the complete closed successor evidence, appends the Social Graph
open epoch, persists the immutable release and clears the live drain marker
in one transaction. The historical transition retains its exact replay floor.
The release is one-shot; a failed response after commit requires inspecting
the durable release, not repeating the mutation. Runtime admission is restricted
to the released route and topic/group inventory. No old group fallback.
This is a maintenance cutover, not a live switch. Further route changes
are not supported. Host completion compaction requires permanent retirement. Do not perform production release
until the migration and multi-owner runtime integration tests have passed.

Successor cursor admission verifies the saved physical broker group ID,
topic/partition incarnations and partition inventory, not just group name.
Host delivery, standalone contract consumers and the independent build
dispatcher check before joining and again before exposing the opened cursor;
failed checks close the cursor without polling or committing offsets. The
running-group observation reads offsets on the pinned physical topic and
rechecks the saved group/topic/partition identity after those reads. It
does not reset positions or require live tails to remain frozen, and permits
replicas. The connector also checks the physical group ID around SDK
initialization, pins the admitted ID across cursor reopens within the same
connector connection, and checks it before exposing a delivery or committing
an ACK. A known missing or changed group refuses reopen. Generation 1
retains its existing deployment-owned first-join contract after a full
connector/process restart; the in-memory pin is not durable authority.
For an explicitly enrolled first-generation journal, the immutable
PostgreSQL subscription inventory now also fences group admission across
process restarts and first-generation settlement. See
[Fresh subscription enrollment](../../../crates/modules/rustok-iggy/docs/README.md#enroll-a-fresh-first-generation-subscription-inventory).
Unregistered installations retain their previous startup contract during
the staged rollout. No automatic restoration of a lost group is supported.
These observations are not a broker-issued lease against later
administrative mutations. Source regressions are authored but unrun.

### Historical subscription adoption

The supported server composition (Forum and Social Graph features enabled)
can explicitly adopt a fully settled, unregistered generation-1 standalone
Iggy journal on its current route:

```sh
rustok-server adopt-historical-subscriptions manifest.json <operator-uuid> --attest-offline
```

Use `RUSTOK_JOURNAL_PREFLIGHT_DATABASE_URL` for the writer database. The
bounded JSON manifest contains `route`, `config` (the exact Iggy
configuration), `required_groups` (a topic-to-array-of-group-names map), and
`module_build_max_rows` (1..=1,000,000; the same explicit total budget
and fenced scan as rebind). Include exactly the supported non-host
owner groups for Forum Search, Social Graph Index and Module Build; Events
adds the canonical host group on every journal topic. Any omitted, duplicate
or unknown group refuses adoption. Protect manifest credentials.

Close writer admission, completely drain WAL and every group, stop all
participants and prevent broker administration. Social Graph must already
have its canonical namespace paused and an exact recorded coordinated drain
observation for that generation and physical boundary. The command checks
Forum Search owner heads, Module Build settlement, Social Graph owner
receipts, all neutral poison receipts, the host publication/completion
bijection and full retained broker history under the existing maintenance
fences. It repeats broker and WAL observations before committing.
A non-pristine history is accepted only through this explicit historical
path; no successor group, rebind or offset reset is performed.

The immutable inventory records `admission_kind = historical` and the
observed acknowledged tails as minimum future offsets. It establishes a
settled baseline rather than proving an unrecorded past physical identity.
Reopen owner and journal admission separately using their existing operator
protocols only after verifying the record. A failed response after commit
requires inspection, not another adoption attempt. The command cannot
repair missing groups, incomplete retained history or unknown owner
obligations. Mandatory startup enforcement, installer integration and live
migration/restart evidence remain open.

### Released successor same-route lifecycle

The journal CLI supports begin-drain and cancel-drain for a released generation
2 on its existing route. The admission row and maintenance relation fences are
acquired before the generation is checked. The slot must be at or above the
immutable transition replay floor, and any live successor drain must be
strictly newer than that floor. Cancellation requires the exact current drain
LSN and synchronous commit; it never releases an unreleased successor or a
retired journal. Drain status remains a WAL observation, not owner settlement.
The ordinary profile save and another route rebind remain refused for
generation 2. Use the separate offline retirement command below only after
generation-aware global settlement.

### Two-generation host retirement diagnostic

After closing and fully draining the released successor, stop all workers
and the replication reader. Run
`rustok-server verify-successor-host-settlement manifest.json --attest-offline`.
Only the target broker must still exist. This diagnostic checks exact WAL
feedback and checkpoint equality above the immutable transition floor, both
generations' publication/completion bijection, historical completion tails
against the saved predecessor boundaries, and current completion tails
against the observed successor. It refuses any extra, missing or recreated
target group/partition incarnation and repeats broker/WAL observations
under maintenance SQL fences. It does not mutate receipts, admit Outbox or
authorize retirement; owner and neutral receipt settlement still need a
separate generation-aware proof.

### Two-generation owner settlement diagnostic

With the same stopped successor and closed writer admission, run
`rustok-server verify-successor-owner-settlement manifest.json --attest-offline`.
It requires the exact committed owner pairs and verifies all three supported
owners in deterministic order before host settlement, holding their fences
through the final broker/WAL re-observation. Social Graph checks the retired
predecessor, committed closed target evidence, matching released owner epoch,
both namespaces' physical receipt coordinates, and absence of unsettled owner
poison receipts. Forum Search and Module Build recheck their global ledgers
under their existing owner fences. Module Build's manifest row budget still
limits the exhaustive scan; exceeding it refuses settlement. This is a
read-only diagnostic, not neutral receipt settlement or retirement authority.
External worker quiescence remains mandatory.

### Two-generation global neutral receipt settlement

Run `rustok-server verify-successor-global-settlement manifest.json --attest-offline`
with the released successor fully drained and every external participant
stopped. In the same maintenance transaction as owner and host checks, the
neutral receipt store rejects incomplete ACK bookkeeping, incomplete SQL
visibility and any physical coordinate outside its permitted boundary.
Because neutral receipt keys have no route field, retired-only groups use
sealed predecessor tails; every released group name uses only current tails,
including reused names and empty partitions. This relies on the original
closed transition/release rule that every target group had no neutral
history at handover. There is no fallback to a historical tail, no timestamp
inference, and no deletion of evidence. Broker identity and WAL are
re-observed before returning. This remains diagnostic: it does not fence
external broker administrators or authorize retirement/profile changes.

### Atomic retirement of the released successor to Outbox

Provision the Outbox schema, use the serving deployment's normal
`RUSTOK_ENV` / `RUSTOK_CONFIG_DIR` configuration and the writer database URL
in `RUSTOK_JOURNAL_PREFLIGHT_DATABASE_URL`. Close and drain the released
successor and stop every external writer, relay, consumer, publisher and
broker administrator. Run:

```sh
rustok-server retire-journal-successor-to-outbox manifest.json <transition-observation-uuid> <retirement-operator-uuid> --attest-offline
```

The destination is explicitly Outbox. Events coordinates global settlement
and atomic retirement; its internal target contract supplies the relay
execution-policy admission and local resume checks. The command does not
admit another backend or migrate the independent Iggy Module Build consumer.
Any additional destination requires implemented admission, subscription
restoration and continuation contracts, not just a selectable profile.

The operator command reruns the complete global settlement; it never consumes
a saved diagnostic report as authority. The relay execution policy is bound
or verified first, followed by owner and neutral receipt fences, the Events
profile fence, journal and Outbox settlement. It requires the exact historical
transition identity and both route fingerprints, the current stopped broker
inventory, the exact WAL floor and local Outbox resume admission. It repeats
the broker and WAL observations before recording immutable journal retirement
and persisting the Outbox profile with the operator in one SQL transaction.
Failure before commit rolls back both changes and any newly bound relay policy.

The retirement receipt retains current successor boundaries; predecessor
boundaries and owner pairs remain in the immutable transition observation.
Do not delete receipts, change broker positions or drop the journal as part of
this operation. If the command response is lost, inspect the durable profile
and retirement receipt before any retry. Restart all writers with the Outbox
profile and disable Iggy-only worker flags before reopening ingress. External
quiescence is still mandatory: SQL locks are not a distributed broker lease.
The focused PostgreSQL regression source exercises rollback of the retirement
row when the profile write is suppressed, then checks the successful storage
pair in a rollback-only fixture. A separate journal fixture rejects a forged
host report. Neither fixture proves full multi-owner broker settlement.
Full multi-owner PostgreSQL/broker execution and final runtime verification
remain pending.

### Safe host completion compaction

After irreversible successor retirement and persisted Outbox selection, apply
the completion-compaction migration and keep all external participants stopped.
Use the same writer database URL; the old and successor brokers and replication
slot need not remain available.

```sh
rustok-server compact-retired-journal-completions <transition-observation-uuid> 1024 --attest-offline
```

Each transaction transfers at most 4096 exact canonical host completions into
their existing permanent publication records. The publication UUID, publication
hash, generation, scope, completion payload hash and physical coordinates
remain reconstructable through `iggy_host_completion_evidence`. The legacy
unscoped topic is retained explicitly; its route comes from the immutable
predecessor identity. The operation verifies the complete combined history and
both sealed inventories before and after each batch. The mutation count is
bounded, but those evidence scans are global; size the offline window accordingly. Run until a batch reports
zero; retry after an uncertain result does not transfer a row twice. A database
trigger permits only an exact one-time transfer and deletes the source in the
same statement; direct deletion, rewriting evidence and new retired journal
completions are refused. Rollback of the migration after compaction is refused.

This is lossless reduction of host rows and indexes, not expiry of publication
identity. It deliberately retains owner-specific and neutral poison receipts,
the replay floor, checkpoint, transition and retirement. Their lifetimes are
not implied by host retirement. Physical disk reclamation follows ordinary
PostgreSQL vacuum policy. The scoped PostgreSQL compaction regression passed
in run 48955068872; live end-to-end successor cutover remains unverified.

### Final cutover verification: publisher exclusion and checkpoint finality

The canonical Outbox storage writer rechecks journal admission in every
publication transaction, including cached transports and write-once calls.
An initialized journal (even before broker binding) fences Outbox until its
matching permanent retirement. Incomplete history or active row-security
filtering fails closed. After retirement, Outbox publication checks the
permanent journal UUID ledger; old Iggy IDs cannot become new Outbox work.
Iggy likewise checks the optional permanent historical Outbox UUID ledger.
A cross-profile UUID collision is a conflict, not proof of a successful replay.
Neither backend requires the other backend to be installed on a fresh schema.
The retired-journal Outbox path requires READ COMMITTED and permission to
read and acquire the admission/checkpoint/retirement relation fences. The
checkpoint-finality migration also forbids identity changes and WAL regression,
and freezes the entire checkpoint after retirement.

These are additional SQL/runtime safeguards, not distributed admission for
external broker operators. Initial schema/slot provisioning and every route
transition still require stopped external participants. Existing raw SQL
writers are outside the supported publication API and must not bypass it.
The scoped CI results below cover the storage regressions, but do not prove
the full live successor cutover.
For release acceptance, execute the focused PostgreSQL regression sources
against an isolated database with schema creation privileges (set
`RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL`):

```sh
cargo test -p rustok-outbox-storage --lib outbox_writer_respects_journal_retirement_and_permanent_identity -- --ignored
cargo test -p rustok-iggy --test postgres_journal journal_rejects_historical_outbox_publication_identity -- --ignored
cargo test -p rustok-iggy --test postgres_journal closed_journal_rebind_retains_checkpoint_and_admission_fences -- --ignored
cargo test -p rustok-events-module --features profile-control --lib retirement_and_profile_write_rollback_together -- --ignored
```

Then run the live multi-owner transition, restart all writer profiles, verify
rejection of old IDs and successful delivery of new IDs, repeat compaction
after interruption, and verify that the retired publisher and consumers
cannot start again. The storage fixtures do not replace live broker evidence.

### Cursor-side retirement fence

Journal host consumers commit completion before ACK, then reacquire the
journal maintenance fence for the actual broker acknowledgement. Specialized
contract cursors retain the route and generation captured at startup, check
both sides of polling, and hold the same fence across normal ACK, decode
failure ACK and DLQ publication. Legacy Outbox/Iggy cursors remain unchanged.
The SQL fence excludes offline SHARE/EXCLUSIVE settlement while a broker
operation is admitted. It is not held during idle polling or owner preparation;
owner effects still require their own durable admission and receipts. A failed
or uncertain broker operation is not proof of completion; external operators
must still enforce full deployment quiescence. The separate two-connection
PostgreSQL regression checks both lock directions, closed-drain admission,
wrong generation and post-retirement refusal.

The isolated CI workflow `event-journal-postgres-evidence.yml` runs the
focused storage regressions, the two-connection consumer-fence test and the
existing real PostgreSQL/Iggy journal and module delivery fixtures. The latter
also checks a cursor admitted before a fixture retirement cannot receive,
ACK or send to DLQ afterwards and its broker offset is unchanged. It uses
only disposable runner-local services, pinned images and the exact source SHA.
This workflow does not yet execute the complete multi-owner successor cutover.
Report only the individual scenarios that actually passed on a recorded SHA;
a failed overall run is not a release acceptance result.

The scoped CI run at `4885efd4d1172857395ef7c7f2cfc7ed90d4fbfd`
compiled the three test targets and passed the Outbox metrics check and both
cross-profile UUID regressions on PostgreSQL 16.16 with logical WAL.
The closed-rebind fixture then failed with SQLSTATE 25P02; the pre-release
negative query is now isolated in a savepoint so an absent release relation
does not abort the outer fixture. CI collects independent case results even
when a case fails, while still failing the job overall. No complete cutover
or subsequent test pass is asserted by this correction.

The subsequent [CI run 48955068872](https://github.com/RusTokRs/RusTok/actions/runs/48955068872)
at `16a338d3096bc18a7a481c0bafbd51e66764e94a` compiled all three targets and
passed eight of nine scenarios: Outbox metrics, both historical UUID guards,
closed rebind and lossless compaction, two-connection consumer exclusion,
consumer publication scope, atomic retirement/profile rollback, and real Iggy
module delivery, graceful shutdown and stale-cursor refusal. The real WAL
publisher fixture stopped before initialization because it expected the older
checkpoint-range diagnostic rather than the distinct missing-checkpoint
diagnostic introduced by generation admission. The fixture now requires that
specific refusal and verifies the slot remains idle and its WAL position is
unchanged. A new run must establish the remaining publisher evidence; the
full multi-owner transition is still unverified.

[CI run 48956101480](https://github.com/RusTokRs/RusTok/actions/runs/48956101480)
at `7685ff296212a67a0ff35fdef683e236f5c8a44f` completed successfully:
all nine scoped scenarios, including the real WAL publisher fixture, passed.
The next evidence case, `live_host_journal_rebind_release_retire_to_outbox`,
uses a fresh dedicated PostgreSQL database and two distinct Iggy streams.
It installs the real journal, Outbox and connector storage migrations and a
host profile fixture, performs two real WAL deliveries with host completion
receipts, closes and releases the successor through Events, commits retirement
and the Outbox profile together, delivers a fresh local Outbox event, and
checks bounded compaction and publisher re-resolution. This is host-only
coverage with no specialized owner groups, not proof of Forum, Social Graph
or module-build owner settlement. Its first run is pending.

[CI run 48959374233](https://github.com/RusTokRs/RusTok/actions/runs/48959374233)
at `cb6b2e746def33bf440142139b44f18afa44f574` passed all ten scoped cases.
The live host-only lifecycle delivered both generations, released the
successor, resumed local Outbox delivery, and verified compaction and
publisher re-resolution. The next case exercises the actual Social Graph
physical owner selection, release and Index projection through both journal
generations. It uses a separate disposable database and two dedicated
streams; it deliberately checks owner omission and wrong observation refusal.
[CI run 48961193322](https://github.com/RusTokRs/RusTok/actions/runs/48961193322)
passed the ten existing cases, but the Social Graph case did not start due to
a SHA-256 0.11 formatting compilation error in the source-route CLI. The
digest encoding is corrected; a successful new run is still required.
The complete three-owner composition remains to be exercised.

### Forum Search owner handover evidence

The ignored host test `forum_search_owner_rebind_requires_exact_settled_checkpoint`
uses the actual server Forum revision and Taxonomy adapters, Forum category
commands, transactional WAL publication, durable Search inbox and Search
reconciliation. It requires a fresh disposable database named
`journal_forum_owner` with logical WAL and the existing journal fixture
environment variables. It checks that broker acknowledgement alone cannot
settle an unresolved inbox, that the checkpoint contains the exact root event
identity, that closed admission and a wrong observation refuse activation,
and that the successor projects a second revision before global settlement.
Both category documents and both terminal inbox identities must survive the
handover. This is a Forum-only owner fixture, not full three-owner evidence.

```sh
cargo test --locked -p rustok-server --no-default-features --features mod-forum --lib forum_search_owner_rebind_requires_exact_settled_checkpoint -- --ignored --nocapture --test-threads=1
```

Source authored; compilation and execution are pending. The Social
Graph CI run is independent. Do not use this unexecuted fixture as production
release or retirement evidence.

### Module Build cursor admission

The independent dispatcher now checks journal generation before and after
polling and retains the exact publication verification transaction through
the actual broker ACK. Previously the transaction committed before the ACK,
leaving an offline settlement race. The existing PostgreSQL
`journal_consumer_operation_excludes_offline_settlement_and_retirement`
regression now exercises the publication verification path with a real
ModuleBuildQueued envelope and retained legacy publication hash. It checks
both lock directions and retirement refusal. The fence does not span remote
worker execution. Full live Module Build owner handover and the three-owner
composition remain unverified.

### Module Build owner handover evidence

The ignored host test `module_build_owner_rebind_preserves_terminal_results`
uses the real server settlement adapter, the two production queue migrations,
the database-selected Events publisher, the production independent Iggy
dispatcher and real PostgreSQL WAL. Only the remote build worker is replaced
with a deterministic cancelled-result port; it checks that a live claim
still blocks owner settlement before returning. The test uses distinct
tenants and broker streams, verifies the queued/live/terminal owner
lifecycle, idempotent submission and terminal redelivery, closed successor
and wrong-observation refusal, exact host completions for queue and result
events and global settlement. A deliberately undersized owner inventory
must fail. It does not execute Cargo, test the remote mTLS worker, or retire
the successor.

Use a fresh disposable database named `journal_build_owner` and the
existing journal fixture environment variables. The dispatcher is a
server dev-dependency only; no production dependency is added.

```sh
cargo test --locked -p rustok-server --no-default-features --features mod-forum,mod-social_graph --lib module_build_owner_rebind_preserves_terminal_results -- --ignored --nocapture --test-threads=1
```

The source scenario has not yet been compiled or executed. It is not
production cutover evidence or proof of the three-owner composition.

### Three-owner journal retirement evidence

The ignored server scenario `three_owners_rebind_release_retire_to_outbox`
composes the actual three settlement adapters and exact manifest group
inventory, with a single disposable PostgreSQL WAL slot and two broker
streams. Each generation submits and settles a real Module Build queue
request (deterministic remote worker port), publishes a Social Graph typed
relation fact and executes a Forum category command through Taxonomy.
Both domain consumers must account for unrelated events on their shared
topic before the offline boundary is accepted.

The scenario deliberately leaves the Forum inbox unresolved after broker
drain in each generation. The first refusal must not commit a namespace
transition; the second must not retire the journal or change the publisher
profile. It also exercises every omitted owner, a too-small build inventory,
closed admission, wrong observation, exact release, all-owner settlement,
atomic retirement and bounded host compaction. It checks retained Social
Graph physical completions, Forum documents and exact head, build results
and permanent publication identities. It does not run an actual remote
build or test post-retirement owner delivery under Outbox.

Use a fresh disposable database named `journal_three_owners` and the
existing journal fixture environment variables:

```sh
cargo test --locked -p rustok-server --no-default-features --features mod-forum,mod-social_graph --lib three_owners_rebind_release_retire_to_outbox -- --ignored --nocapture --test-threads=1
```

Source authored; compilation and execution remain pending. The scenario
does not constitute successful live cutover or production retirement evidence.

### Independent Module Build subscription through Events

The owner-facing queue consumer does not select a transport. Its independent
host uses `database_publisher` for transactional publication and
`IggyConsumerRuntime::for_database` for the currently implemented broker
subscription. Events owns the opaque cursor, generation checks, exact
publication admission, acknowledgement fence and cursor shutdown. A retired
journal cannot be interpreted as legacy broker authority. The three-owner
retirement scenario checks both former routes are refused after Events
changes profile. No direct Outbox polling or substitute delivery path is
introduced. Outbox is a concrete supported retirement target, not the
platform's generic delivery API. Resuming Module Build on another backend
requires an admitted Events subscription adapter for that backend; the
existing standalone dispatcher cannot claim that support. Source changes
and extended regression are not yet compiled or executed.
