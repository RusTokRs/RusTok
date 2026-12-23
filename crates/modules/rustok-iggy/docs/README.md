# Documentation `rustok-iggy`

`rustok-iggy` is a transport crate for streaming event delivery based on Iggy. It
implements `EventTransport` and holds transport-level abstractions over
`rustok-iggy-connector`, without owning the connection/mode lifecycle itself.

## Purpose

- publish the canonical Iggy-based `EventTransport` surface for the platform;
- hold serialization, topology, DLQ and consumer-group abstractions inside the transport crate;
- separate transport behavior from connector-level connection management.

## Responsibilities

- `IggyTransport` and transport-facing configuration;
- JSON/MessagePack serialization and deserialization for publish and read paths,
  including root-envelope revalidation after decode;
- management of topology, persistent receive/ack cursors with connector metadata (`offset`/opaque `ack_token`), DLQ and health abstractions;
- observability hooks for the transport layer;
- no ownership over bundled/external connection lifecycle.

## Integration

- depends on `rustok-iggy-connector` for bundled/external mode abstraction and low-level message I/O;
- implements `EventTransport` for the platform event system;
- routes `module.build.queued` to the dedicated `module-build` topic so the
  build dispatcher does not consume unrelated domain events;
- exposes `PersistentConsumerGroup`, which retains the same remote cursor for
  receive and offset acknowledgement; callers must acknowledge a delivery
  before receiving another one;
- callers of `PersistentConsumerGroup` and `PersistentContractConsumerGroup`
  await the group's `shutdown()` on worker exit before closing the shared
  `IggyTransport`. The broker can reassign the partition without advancing past
  an unacknowledged delivery;
- exposes typed root poison delivery through `receive_delivery`, preserving
  exact bytes and source cursor metadata for owner-directed DLQ publication;
- typed contract schema-validation failures may retain candidate envelope
  tenant/UUID/type/canonical payload for an exact Outbox source-row check; raw
  deserialization failures never invent a domain identity;
- does not expose an in-memory consumer-group registry or a per-partition
  re-subscribe acknowledgement path, because either could acknowledge on a
  different broker cursor than the one that received the delivery;
- must remain a transport crate, not a connector/runtime configuration bucket;
- any changes to transport contracts must be synchronized with outbox/event docs and connector docs.

## PostgreSQL journal startup

The PostgreSQL journal opens its publisher through `PostgresJournalTransport`.
It requires a retained permanent logical `pgoutput` slot and an empty
publication on the writer's primary database. On startup it compares
`IDENTIFY_SYSTEM` on the gated replication session with the writer database,
then checks that this exact backend acquired the slot and that the database,
publication and retained WAL positions match the pre-start observation.
The writer's SQL role needs permission to execute `pg_catalog.pg_control_system()`
for this startup check. The replication connection needs the deployment's
replication privileges.

An explicit cutover initializes `iggy_journal_checkpoint` from an idle slot
before enabling the writer. PostgreSQL stores the slot, database and publication
identity and its initial position. The publisher first obtains persisted Iggy
acknowledgements for every event through a committed transaction. It then
durably extends the admitted position and only then sends WAL feedback. A
batch shares one checkpoint write and can flush when its size limit or frame
wait deadline is reached. The checkpoint contains positions and identity only.
When there is no event checkpoint progress, the publisher emits a small
transactional heartbeat after ten seconds. It advances through earlier WAL
only after the heartbeat's commit is decoded in order. Heartbeats stay in
PostgreSQL and carry no event or Iggy delivery obligation.

The first reader records the admitted Iggy route while it holds the slot,
only after verifying the prepared immutable subscription inventory.
Initializing the PostgreSQL checkpoint alone leaves writes closed.
Preparation also leaves the checkpoint unbound; it cannot grant a writer
authority to publish. Once a reader has bound
the route, the writer can record events while the publisher is offline
provided PostgreSQL retains the admitted WAL. The route includes the observed
topic and partition incarnations. Later startups require the same route and a WAL
checkpoint can advance only under that binding. Moving to another broker
or rebuilding a topic requires a coordinated transition.

The publisher and module consumer accept host shutdown signals. The publisher
finishes the current WAL transaction and saves its final checkpoint before
closing the replication connection. It verifies that PostgreSQL has released
its reader's slot ownership before shutdown succeeds. If the final WAL feedback was still
pending, a new reader can replay the same accepted event. The consumer
finishes an admitted effect and its acknowledgement, leaves later deliveries
pending and closes its group cursor before the connector can be shut down.

On restart the slot's confirmed position must be between its initial position
and the durable admitted position. A lagging confirmation can replay safely.
Replacing or advancing the slot past the admitted position stops both new
journal writes and publisher startup. Initialization refuses to overwrite a
checkpoint or initialize a journal that already contains event evidence.
Retention operations, an intentional route change and promotion or restore of
the PostgreSQL history remain controlled deployment operations.

Independent owner processes sharing this database can use
`PostgresJournalTransport::from_bound_checkpoint` to validate the admitted
slot, publication, and broker binding. They supply this transactional writer
to their domain services while the deployment's Iggy publisher owns replication.
An initialized checkpoint without an admitted broker keeps independent writers
paused. Restart those processes on controlled profile changes.

### Enroll a fresh first-generation subscription inventory

Apply `JournalFirstSubscriptionInventoryMigration` through the journal
migration list. The singleton PostgreSQL record retains the exact physical
route and pristine group boundaries. Update, delete, truncate and a second
enrollment are refused; generation 2 still uses its released inventory.

The operator-only source command is:

```sh
rustok-iggy-journal enroll-fresh-subscriptions <slot> <publication> manifest.json <operator-uuid> --attest-offline
```

Use the same database environment variable as the other journal commands.
The bounded JSON manifest has fields `route` (the admitted route fingerprint),
`config` (the exact Iggy configuration), and `required_groups` (an array of
objects with `topic` and `group` strings). Supply all required owner and
external groups; the canonical host group is included automatically for
each journal topic. Duplicate required pairs and unknown topics are refused.
All groups must already exist. Keep manifest secrets protected.

Enrollment requires an already bound generation-1 journal, closed admission,
a stopped slot with the exact confirmed/admitted WAL boundary, synchronous
commit, empty publication and host completion history, and an empty retained
topic with absent committed offsets for every group. Keep all writers,
consumers and broker administration offline. The observer does not start a
broker or join groups. Two full inventory observations and the WAL evidence
must agree before the record commits. This command does not reopen admission
or reset positions. If commit is ambiguous, inspect the singleton rather
than repeat the mutation.

Once enrolled, runtime group checks require the saved group, route and
partition identity, and first-generation settlement checks the complete
inventory. Normal offset progress is allowed. This is an observational
contract, not proof against metadata-preserving restore.

Historical adoption is a separate Events operator operation documented in
[server event transport](../../../../apps/server/docs/event-transport.md#historical-subscription-adoption).
Apply both first-inventory and admission-kind migrations. A historical
record retains the verified drained tail for each partition; its stored
positions are minimum recovery offsets, not values to write back to the
broker. Runtime reuses initialized-boundary verification, and settlement
rejects a missing or lower tail. Existing fresh records retain their
pristine meaning; generation-2 evidence is unchanged.

Rollout remains incomplete for already bound, unregistered generation-1
installations. They retain their prior deployment-owned startup contract
until mandatory historical admission is enforced. New unbound checkpoints
require the prepared inventory before the first publisher can bind.
The separate fresh enrollment command above remains for a previously
bound, drained but pristine journal; it is not the initial preparation path.
No live adoption, enrollment or restart evidence has been obtained.

### Initialize the first checkpoint

Use the `rustok-iggy-journal` binary with the `iggy` crate feature. Apply
`EventEvidenceMigration` and `JournalCheckpointMigration` to the writer database,
and provision the permanent logical `pgoutput` slot and empty publication on
its primary. Keep event writes paused and finish delivery on the previous
route. Set `RUSTOK_IGGY_JOURNAL_DATABASE_URL` from a deployment secret to the
writer's PostgreSQL URL. The command's SQL role needs access to
`pg_catalog.pg_control_system()`, read access to `iggy_event_publications`,
and insert access to `iggy_journal_checkpoint`. Use synchronous commit.

```sh
rustok-iggy-journal initialize-checkpoint rustok_events rustok_events_pub
```

Pass the slot and publication names provisioned for the deployment. The command
only records the starting position in PostgreSQL. The normal publisher startup
later binds the selected Iggy route only after initial subscription
preparation. Run initialization once per journal. A repeat exits with an
error and leaves the committed checkpoint intact.

### Prepare initial subscriptions before publisher startup

Apply the complete canonical journal schema, provision the dedicated broker
topology and create all required groups before starting any journal writer
or reader. The host group is required on every journal event topic; the
manifest must declare every additional owner/external group exactly once.
No broker group may have committed offsets or retained event history.
Stop all consumers and prevent broker administration while preparing.

Inspect the running broker's actual route using the exact Iggy configuration:

```sh
rustok-iggy-journal inspect-subscription-route iggy-config.json
rustok-iggy-journal prepare-initial-subscriptions rustok_events rustok_events_pub manifest.json <operator-uuid> --attest-offline
```

The second command uses the same manifest shape as fresh enrollment above,
including the observed route fingerprint and exact configuration.
It verifies an idle, unbound generation-1 checkpoint at its untouched
initial/admitted/confirmed WAL position, empty publication and completion
history, open drain state (writes remain fenced by the unbound route),
synchronous commit, and complete stable pristine group inventory.
It records the inventory only, never binds the route or joins groups.
Before binding, an identical retry with the original operator verifies
the saved evidence without rewriting it; a changed group, route, WAL
position, operator or inventory refuses preparation.

The first real publisher re-observes all saved pristine boundaries before
and after acquiring the slot and requires the exact WAL floor and saved
fresh inventory when binding. The Events host additionally requires its
configured owner groups to be included. Startup no longer creates missing
groups; prepare them explicitly. This is the source-level installation
boundary, not yet an automated step of the shared InstallPlan. The explicit
Iggy installer selection accepts only an already prepared, bound journal
with open writer admission and generation-appropriate durable subscription
evidence. It checks database admission without launching a broker or
changing profile. Existing bound deployments follow historical/fresh
enrollment as appropriate. The known live journal fixtures use this
preparation path but are unrun.

### Reverse drain boundary

On an installation created with the Iggy-only schema, complete the admitted
Outbox provisioning phase while business writers are paused and before saving
Outbox. The phase extends the installed Iggy journal and keeps the existing
publication and receipt evidence. Follow the [migration contract](../../../../docs/guides/safe-database-migrations-and-squashing.md)
for admission and recovery of that phase.

Apply `JournalDrainMigration` and `JournalRetirementMigration` for the write
admission guard and durable retirement receipt. Each
publication reservation shares the admission row lock through its owner
transaction. With business writers paused, `PostgresJournalTransport::begin_drain`
takes the exclusive lock without waiting and emits a transactional heartbeat.
A retry returns the same WAL position while that drain is pending. The journal
publisher continues forwarding through the heartbeat and `drain_status`
reports when the slot has durably confirmed it. Keep the required consumers
running through the drain so they can acknowledge any redelivery after a
publisher restart.

With the same journal database URL and an operator role that can read and
update `iggy_journal_admission`, use the journal command to close, observe or
reopen admission. The cancel command takes the boundary printed by `begin-drain`.

```sh
rustok-iggy-journal begin-drain rustok_events rustok_events_pub
rustok-iggy-journal drain-status rustok_events rustok_events_pub
rustok-iggy-journal cancel-drain rustok_events rustok_events_pub "$boundary_lsn"
```

`verify_drained_group` checks an individual consumer group's durable
offsets against all partition tails on the admitted broker. `verify_topic_drain`
requires every named group to exist and checks every registered group on the
topic. The host saves Outbox only after every journal topic, durable host
receipt and deployment-declared group passes. The retirement receipt preserves
the WAL boundary and the broker identities and cursor boundaries checked by
the host. Its foreign key keeps the journal admission closed. Before retirement,
`cancel_drain` can reopen the current boundary when a handler needs to publish
a follow-up event.

## Verification

- targeted compile/tests for transport configuration, serialization/deserialization, consumer consume path, topology and DLQ abstractions;
- integration tests are needed when changing the real Iggy SDK path;
- integration fixtures inherit both persisted durability defaults from `TopologyConfig::default()`.
  Set a different value explicitly when the test exercises that durability mode;
- structural verification for local docs and connector/transport boundary.

## Related documents

- [README crate](../README.md)
- [Implementation plan](./implementation-plan.md)
- [Documentation of `rustok-iggy-connector`](../../rustok-iggy-connector/docs/README.md)
- [Deduplication recovery window policy](./dedup-recovery-window-policy.md)
- [DLQ duplicate alert policy](./dlq-duplicate-alert-policy.md)
- [DLQ duplicate alert observability](./dlq-duplicate-alert-observability.md)
- [DLQ duplicate alert runtime](./dlq-duplicate-alert-runtime.md)
- [DLQ duplicate alert server observer](./dlq-duplicate-alert-server-observer.md)
- [DLQ duplicate inspection](./dlq-duplicate-inspection.md)
- [DLQ duplicate rolling window](./dlq-duplicate-rolling-window.md)
- [DLQ duplicate moving window scan](./dlq-duplicate-moving-window-scan.md)
- [DLQ duplicate external scan](./dlq-duplicate-external-scan.md)
- [DLQ duplicate external scan runtime evidence](./dlq-duplicate-external-scan-runtime-evidence.md)
- [DLQ duplicate fair window external scan runtime evidence](./dlq-duplicate-fair-window-external-scan-runtime-evidence.md)
- [DLQ duplicate moving window external observer runtime evidence](./dlq-duplicate-moving-window-external-observer-runtime-evidence.md)

## Publication identity and acknowledgement boundary (2026-11-27)

Canonical root and sealed event UUIDs now populate the Iggy message header
ID without translation. Non-UUID publication keys, including the existing
DLQ replay attempt keys, map to a fixed namespaced UUIDv5; nil UUIDs and
empty keys are rejected. The namespace and the existing partition routing
must remain stable across retries. Explicit direct-mode publication awaits
the broker reply rather than accepting background enqueue as delivery.
No-SDK external connections and publications fail closed. The private
PostgreSQL journal drain helpers are compiled only with the SDK feature. The dedicated
poison-DLQ path retains its existing identity and partition mapping.
The strength of the broker response still depends on topic/server durability
and the reviewed broker deduplication policy. Successful direct send is not
a physical persistence proof or consumer cursor acknowledgement. An empty
confirmation list can be legitimate (including a duplicate response); no
broker offsets or persistence guarantees are inferred. Older publications
without the header identity cannot be retroactively deduplicated. Changing
topology, partition count or broker destination requires coordinated drain
and recovery. Do not treat SDK producer idempotence as cross-process Outbox
exactly-once delivery.

The relay sends invalid stored envelopes directly to its DLQ before invoking
the target. Every target error, including validation/serialization after a
remote send or a local projection, consumes the bounded ordinary retry
budget instead of assuming there was no side effect. Timeout outcomes remain
unconfirmed and may redeliver the same identity. A successful transport
reply followed by SQL failure or process death may also redeliver; the
existing fenced SQL acknowledgement and consumer idempotency still apply.
No transaction spans the database and the broker.

## Observed broker topic incarnation

Connector startup admits the actual topic ID, creation time and sorted
partition ID/creation-time set, checks the configured partition count against
broker metadata and rejects duplicate partition IDs. Publication requires an
admitted topic, verifies its observed incarnation before and after producer
initialization, and disables implicit stream/topic creation on the send path.
Explicit startup topology provisioning remains supported; it cannot rebind an
already admitted topic in the same connector. Bundled delegates to external.
IggyTransport binds its route fingerprint to the configuration and observed
incarnations; embedded and standalone Outbox use distinct canonical route
keys. Embedded fanout verifies the admitted topology even when primary
publication is skipped on a committed checkpoint. An incompatible bound
route is quarantined, not silently rewritten or resolved by ordinary DLQ replay.
Broker credentials, message counts and offsets are not part of the fingerprint.

Metadata is an observed incarnation, not a cryptographic cluster identity,
broker-issued fencing token or evidence of retained deduplication state.
Metadata-preserving restore, history eviction, broker changes after the
last check, routing-algorithm changes and SDK reconnect races remain outside
this guarantee. The dedicated deterministic DLQ publisher has its separate
existing routing contract and is not covered by the new send checks.
The [connector's live verification](../../rustok-iggy-connector/docs/README.md#observed-broker-topic-incarnation)
covers external connection failover and refusal to publish to a replaced topic.

## Stable partition routing authority (source only)

Ordinary tenant-keyed publications use the single connector-owned
`tenant_partition_index` function, with algorithm
`siphash13-zero-utf8-ff-mod`: SipHash-1-3 with keys (0, 0), over the exact
UTF-8 partition-key bytes followed by byte 0xff, then unsigned 64-bit digest
modulo the nonzero configured partition count. The result is a zero-based SDK
partition index; one-based connector receipt/log numbering is a separate
projection. Tenant UUID keys retain the existing canonical string encoding.
The pinned siphasher dependency is already present in the lockfile. No
standard-library Hash/DefaultHasher behavior is part of the new wire contract.
The algorithm is defined by its exact byte contract and fixed vectors,
not by Rust's standard-library implementation.
Fixed regression vectors cover UUIDs, UTF-8, multiple counts and zero count.
Zero partition count is rejected by the canonical function; callers must
handle absence explicitly. No compatibility helper remains.

The canonical Outbox route fingerprint includes actual configuration,
observed topology and the routing algorithm, without revision tags.
Reconcile incompatible persisted route bindings before delivery; do not rewrite
checkpoints or infer equality from an unknown historical hash. Unbound rows
use the current route without rewriting their UUID. A partition count change
still requires coordinated reconciliation. This is not a migration of broker
messages or consumer offsets, nor a proof of historical ordering/deduplication.

The deterministic poison-DLQ path intentionally retains its separate
numeric UUID modulo mapping (one-based connector number), with explicit
zero-count rejection and fixed vectors. It is not changed to tenant routing.
Source tests added; compilation, live Iggy tests and old/new deployment
equivalence verification remain pending.

## Root consumer poison-delivery boundary

The root-only `PersistentConsumerGroup::receive_delivery` validates
stream/topic metadata before decoding. It returns either a validated root
event or a typed `ConsumedEventDecodeFailure` with exact bytes, partition,
offset and opaque acknowledgement token. The stable UUIDv8 identifies the
connector delivery, not a decoded domain event. Owner code persists or
publishes its terminal poison result before calling
`acknowledge_decode_failure`. Valid sealed contracts are not misclassified
as poison; they require `PersistentContractConsumerGroup`. The legacy
`receive` method is a compatibility projection and discards the typed
failure from its return value, so poison-aware callers must use
`receive_delivery` from the first read.

### Exact offline rebind floor

Global journal preflight requires the stopped replication slot's confirmed
flush LSN to equal the durable admitted LSN, with the closed drain marker
between the initial and confirmed positions. Same-route recovery may replay
an admitted but unconfirmed interval; this is not safe across broker routes.
The global check also rejects RLS-filtered publication, completion or journal
visibility. The narrower owner-local drain observation is unchanged. No
checkpoint rebind or durable replay floor installation is performed here.

### Retained offline rebind observations

The PostgreSQL-only journal observation migration adds immutable audit history
for versioned global preflight evidence. Storage uses exact operator and
payload readback on the caller's fenced transaction; an ID cannot be reused
with different evidence. It deliberately has no foreign key to the mutable
current checkpoint or drain: observations are historical, not an admission
fence, and must not prevent cancelling an abandoned drain. No runtime path
consumes these records as authority. They are not a durable replay floor.

### First-generation publication settlement

Global rebind preflight now requires exact single-generation host history:
all global publication IDs have exactly one canonical host completion on the
current route, every completion belongs to a publication, and no physical
completion coordinate identifies multiple events. Other route/group history
blocks the operation rather than being filtered away. The existing retained
tail checks still apply. This is deliberately conservative because the current
publication ledger contains no route or generation provenance. It neither
infers the event topic from its opaque publication hash nor equates that hash
with the completion's raw broker payload hash. A durable generation-aware
replay/settlement floor and successor admission are prerequisites to actually
changing the route. The standalone retirement path retains its existing
contract. Source PostgreSQL regression authored, unrun.

### Publication generation provenance

The PostgreSQL publication-scope migration adds checkpoint generation (initially
1) and immutable generation, route and canonical topic to every new publication
reservation. The existing global event-ID primary key and semantic digest remain
authoritative across all generations. Exact historical replays do not emit new
WAL. Existing rows remain explicitly unscoped; no guessed backfill is applied.
The insertion guard rejects missing/mismatched scope and the existing admission
guard remains in force. Apply with writers stopped and upgrade all journal
writers together: older binaries cannot create new unscoped reservations after
the migration. Rollback is blocked once scoped publications exist or generation
has advanced. Global first-rebind preflight additionally compares scoped
publication topic and route with canonical host completions and rejects any
checkpoint generation other than 1. This does not advance the generation,
change the checkpoint route, install a replay floor or activate successors.

Host module delivery verifies the semantic publication digest and exact active
journal route/generation/topic before running effects. Historical unscoped
rows are allowed only in generation 1. Raw broker payload digest remains a
separate completion replay check. The completion transaction fences offline
preflight before effects, and holds a shared admission row lock until commit.
Generation advancement and checkpoint rebinding are not implemented here.

### Closed first journal rebind

The first closed transition atomically records the fresh global observation
and exact drain/replay boundary, then changes the checkpoint route and
generation from 1 to 2 without advancing LSNs. The admission foreign key
keeps the old drain marker closed. Checkpoint updates in generation 2 and
normal publisher/host consumer startup are refused pending a separate
activation protocol. Publisher startup takes a transaction-bound checkpoint
relation lock until replication has started. This is not a live migration:
external broker and owner workers must remain stopped and no runtime is
activated. A committed transition cannot be rolled back by migration.

### Publisher delivery provenance and replay-floor guard

The journal publisher captures its generation and initial replay boundary
during fenced startup. Before sending each WAL event it verifies the active
slot PID, route, generation, retained position and exact semantic publication
identity under a checkpoint relation fence retained through broker send.
Unscoped legacy publications are accepted only in generation 1. Transactions
at or below the generation floor fail without sending; heartbeat and WAL
feedback also require the captured generation and a slot at or above the
floor. The generation 2 floor is defined by the immutable closed transition,
not the original checkpoint initial LSN. Generation 2 startup remains
disabled until the successor release protocol and owner startup are wired.
The new per-event SQL read and transaction add overhead; this is intentional
to enforce provenance before broker side effects.

The first successor release records immutable authorization tied to the closed
transition observation. The live drain marker can only be cleared once the
release exists, and a deferred constraint requires both in one transaction.
The historical floor remains fixed; generation 2 checkpoint updates are
monotonic and cannot change route or slot identity. Publisher and consumers
require the release, and the consumer group inventory is checked at startup.
Further route transitions remain unsupported. Generation 2 retirement requires
the Events-owned offline global settlement and Outbox transition. External
deployment quiescence is still required.

Generation 2 consumer startup reuses the existing initialized-boundary
verification against its immutable pristine target boundary, before and
after joining. Matching names alone do not establish group identity.
No offset seeding or cursor rewind is performed; already advanced running
groups may restart on the same admitted incarnation. Later destructive
broker administration is outside this startup observation.

### Same-route drain lifecycle after successor release

A released successor can pause writes with begin-drain and reopen the exact
new drain with cancel-drain. Both operations lock live admission before
validating the checkpoint generation, bound slot and immutable release floor.
The new boundary must be strictly above the historical replay floor. These
operations do not change the broker route, owner admission epoch or replay
floor. Further rebind and the ordinary single-generation retirement proof
remain refused for generation 2; that proof is not reusable across routes.

Two-generation host settlement is now available as a read-only maintenance
check. Each publication must have one canonical host completion on its
recorded route and topic; legacy unscoped rows belong only to the predecessor.
Historical tails come from the retained closed transition and current tails
from the stopped successor, whose group and partition incarnations must
match the released inventory. Unknown, duplicate, missing or mismatched
evidence is refused. Exact confirmed/admitted WAL equality is required above
the original release floor. This diagnostic is not authority for generation 2
retirement or completion deletion. Events uses its full global settlement
transaction to call the Iggy-owned retirement primitive and persist Outbox;
see the [server operator procedure](../../../../apps/server/docs/event-transport.md#atomic-retirement-of-the-released-successor-to-outbox). Runtime verification remains pending.

### Retired host completion compaction

After the released successor is permanently retired into Outbox, the Events
operator can losslessly fold host completion rows into publication identities.
The `iggy_host_completion_evidence` projection reconstructs both retained and
transferred records. No publication identity, owner/neutral receipt or replay
floor is removed. See the
[server operator procedure](../../../../apps/server/docs/event-transport.md#safe-host-completion-compaction).
Storage regression and live runtime verification remain pending.

### Finality and cross-profile identities

The checkpoint-finality migration freezes the retired checkpoint and prevents
regression of its admitted WAL floor or replacement of its physical identity.
Canonical journal publication rejects UUIDs reserved by historical Outbox
identity storage when present; new standalone installations need no Outbox
schema. Conversely, Outbox consults permanent Iggy UUIDs before publishing
new work after retirement. These checks do not authorize live profile changes
or replace external quiescence. Runtime verification remains pending.
