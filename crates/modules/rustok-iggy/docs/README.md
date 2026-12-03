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
No-SDK external connections and publications fail closed. The dedicated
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
