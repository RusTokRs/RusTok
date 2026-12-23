# rustok-iggy

## Purpose

`rustok-iggy` owns the Iggy-based event streaming transport for RusToK.

## Responsibilities

- Implement the RusToK event transport contract on top of Iggy.
- Own transport-level topology, serialization/deserialization, DLQ helpers, and connector metadata hand-off for ack/retry coordination.
- Keep high-level event-streaming behavior separate from connector lifecycle concerns.
- Delegate bundled versus external connection management to `rustok-iggy-connector`.

## Entry points

- `IggyTransport`
- `IggyConfig`
- `TopologyManager`
- `ConsumedEvent`, `ConsumedEventDecodeFailure`, `PersistentEventDelivery`,
  `PersistentConsumerGroup`, and `IggyTransport::open_persistent_consumer_group`
- `DlqManager`

## Interactions

- Depends on `rustok-core` and shared event contracts for the transport abstraction.
- Uses `rustok-iggy-connector` for connection lifecycle and low-level message I/O.
- Can be used by `rustok-outbox` or other event-runtime layers that need durable streaming semantics.
- Exposes only persistent consumer cursors for receive/acknowledgement; the
  former in-memory group manager and per-partition re-subscribe path are not
  safe for durable remote consumers and are intentionally absent.
- Does not invoke module listeners or persist module business completion;
  that acknowledged dispatch adapter belongs to `rustok-events-module`.
- The Iggy SDK cursor uses explicit acknowledgement. Polling and shutdown do
  not commit an offset the owner has not acknowledged.
- Persistent contract readers accept the canonical legacy root format and the
  sealed typed format on shared topics. A legacy root is lifted to the typed
  reader with the same envelope identity and broker acknowledgement metadata.

## Known Limitations / Pending Implementation

The PostgreSQL journal writer and publisher can run independently of Outbox.
Module listener dispatch and durable completion receipts belong to
`rustok-events-module`; this crate remains the broker transport and persistent
cursor adapter. The host activates the Iggy profile and owns worker lifecycle.
See the [Events delivery decision](../../../DECISIONS/2026-12-03-separate-outbox-and-iggy-profiles.md).

Retired successor host-completion compaction is source-wired and lossless;
owner and neutral poison receipts remain untouched. PostgreSQL and live
multi-owner runtime verification remain pending.

## Docs

- [CRATE_API.md](CRATE_API.md)
- [Module docs](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
- [Platform docs index](../../../docs/index.md)

## Publication identity and acknowledgement boundary (2026-11-27)

Canonical root and sealed event UUIDs now populate the Iggy message header
ID without translation. Non-UUID publication keys, including the existing
DLQ replay attempt keys, map to a fixed namespaced UUIDv5; nil UUIDs and
empty keys are rejected. The namespace and the existing partition routing
must remain stable across retries. Explicit direct-mode publication awaits
the broker reply rather than accepting background enqueue as delivery.
No-SDK external connections and publications fail closed. The private
PostgreSQL journal drain helpers are only compiled with the SDK feature. The dedicated
poison-DLQ path retains its existing identity and partition mapping.
The connector now provisions and verifies topic retention, replication
factor, message durability and consumer-offset durability. Both durability
settings default to persisted; the broker's successful produce acknowledgement
therefore waits for its configured stable-storage barrier. This still depends
on broker/storage health and does not prove consumer completion. An empty
confirmation list can be legitimate (including a duplicate response); no
consumer cursor acknowledgement is inferred. Older publications without the
header identity cannot be retroactively deduplicated. Changing topology,
partition count, retention or durability changes the canonical route identity
and requires coordinated reconciliation. Do not treat SDK producer
idempotence as cross-process Outbox exactly-once delivery.

The relay sends invalid stored envelopes directly to its DLQ before invoking
the target. Every target error, including validation/serialization after a
remote send or a local projection, consumes the bounded ordinary retry
budget instead of assuming there was no side effect. Timeout outcomes remain
unconfirmed and may redeliver the same identity. A successful transport
reply followed by SQL failure or process death may also redeliver; the
existing fenced SQL acknowledgement and consumer idempotency still apply.
No transaction spans the database and the broker.

## Outbox last-effect admission (source only)

The connector checks the active caller-owned dispatch fence after producer
initialization, immediately before awaiting the direct send, using the same
canonical event UUID. Bundled mode delegates to that same connector. A
refusal does not start that send; direct non-relay callers remain compatible.
No SQL lock spans network I/O. This is not broker-native fencing: SDK
internal retries, a pause after the check, already sent requests and broker
identity/deduplication continuity remain outside the guarantee. Source only;
compilation and live-broker verification are pending.

## Observed broker topic incarnation (source only)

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
existing routing contract and is not covered by the new send checks. Source
regressions authored; compile and live Iggy tests pending.

## Iggy topic retention and durability policy

The topology policy is applied to the broker rather than merely logged:

- `domain`: 30-day message expiry and a 10 GiB topic-size cap by default.
- `system`: 7-day message expiry by default.
- `dlq`: 365-day message expiry by default.
- `module_build`: no message expiry and no size cap by default.
- A zero age means never expire; a zero size means unlimited.
- All topics use the configured replication factor (default 1), persisted
  message durability and persisted consumer-offset durability by default.

Existing topic expiry and size settings are reconciled through Iggy's topic
update API. Replication factor and durability are create-only settings: an
existing topic with different values fails startup closed and must be
migrated/recreated deliberately. A retention change can make old segments
eligible for deletion; review it as an operational data-retention change.
Because the topic policy is part of the Outbox route fingerprint, reconcile
persisted route bindings before deploying a changed policy.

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

## Root consumer typed poison delivery

`PersistentConsumerGroup::receive_delivery` validates source stream/topic
metadata before decoding and returns either a validated root event or an
exact-byte `ConsumedEventDecodeFailure`. The failure retains partition,
offset, opaque acknowledgement token and raw payload, and derives a stable
connector delivery UUIDv8 without inventing a domain event or tenant ID.
Owner code may build a lossless DLQ entry and call
`acknowledge_decode_failure` only after its terminal durable result exists.
A valid sealed contract is refused by the root-only cursor and must be read
through `PersistentContractConsumerGroup`. The compatibility `receive`
method returns a bounded validation error for poison input; use
`receive_delivery` from the first read when poison handling is required.
Source regression covers exact bytes, stable identity, explicit ACK and
sealed-family refusal. Compilation and execution pending.
