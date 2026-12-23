# rustok-iggy-connector

## Purpose

`rustok-iggy-connector` owns the connection abstraction for Iggy transports in RusToK.

## Responsibilities

- Provide the connector trait used by transport layers.
- Support bundled and external Iggy connection modes.
- Own low-level connection lifecycle and publish/subscribe mechanics.
- Expose connector-owned subscriber metadata (`offset`, `message_id`, `delivery_attempt`, opaque `ack_token`) for offset/ack/retry coordination without defining transport retry, DLQ, or replay policy.
- Keep `ConnectorAckToken` as the connector-owned Iggy-SDK acknowledgement seam; subscribers validate token scope before ack and higher layers still treat tokens as opaque.
- Keep connector concerns separate from higher-level event transport behavior.
- Participate as a deployment-scoped runtime extension; the module trait uses
  the non-toggleable `Core` kind rather than a separate tenant-lifecycle kind.

## Entry points

- `IggyConnector`
- `BundledConnector`
- `ExternalConnector`
- `IggyConnectorControl` / `SharedIggyConnectorControl`
- `ConnectorConfig`
- `TopicDurability` / `TopicTopologyOptions`
- `PublishRequest`
- `SubscriberMessage` / `SubscriberMessageMetadata`
- `ConsumerCursor` for persistent external consumer-group receive/ack
- `ConnectorAckToken`

## Interactions

- Used by `rustok-iggy` as the low-level connection/backend layer.
- Bundled mode manages the Iggy artifact packaged by the module on a supported
  host; it never substitutes an in-memory broker. External mode connects to an
  operator-managed Iggy deployment.
- Can be reused by other transport experiments without pulling in `rustok-iggy` transport policy.
- Keeps Iggy SDK specifics and connector-mode switching out of higher-level runtime crates.
- Schema-only consumers compile without the `iggy` SDK feature: broker topology
  and configuration state is present only in SDK builds. Connection admission
  remains an explicit configuration error when the SDK is absent.

## Docs

- [CRATE_API.md](CRATE_API.md)
- [Module docs](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
- No-compile source guardrail: `node scripts/verify/verify-iggy-connector-source.mjs` from the repository root
- [Platform docs index](../../../docs/index.md)

## Known Limitations / Pending Implementation

- The neutral poison receipt group-scoping migration and Events publication
  identity change are source-wired. Existing receipt state and actual
  publication IDs are preserved; new groups use independent receipt and
  broker publication IDs. PostgreSQL upgrade, real broker multi-group
  restart and retained verification evidence remain pending in the
  [Events implementation plan](../rustok-events-module/docs/implementation-plan.md).

## Publication identity and acknowledgement boundary (2026-11-27)

Canonical root and sealed event UUIDs now populate the Iggy message header
ID without translation. Non-UUID publication keys, including the existing
DLQ replay attempt keys, map to a fixed namespaced UUIDv5; nil UUIDs and
empty keys are rejected. The namespace and the existing partition routing
must remain stable across retries. Explicit direct-mode publication awaits
the broker reply rather than accepting background enqueue as delivery.
No-SDK external connections and publications fail closed. The dedicated
poison-DLQ path retains its existing identity and partition mapping.
The connector applies the configured topic retention, replication and
durability policy during topology setup. Persisted message and consumer-offset
durability are the defaults; the actual broker policy is verified and included
in the admitted topic incarnation. A successful send still does not prove
consumer completion or cross-process exactly-once delivery. An empty
confirmation list can be legitimate (including a duplicate response). Older
publications without the header identity cannot be retroactively deduplicated.
Changing topology, partition count, retention or durability requires
coordinated route reconciliation.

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
Persistent consumer-group admission checks the pinned topic and the
physical group ID around SDK initialization. An already observed group must
retain its ID; an initially absent group is accepted only if the SDK opens
a group that is subsequently observed with the expected name and partition
count. The connector pins the first admitted group ID for each stream/topic/
group within its connection lifecycle. Later opens reject a missing or
different pinned group before SDK initialization; concurrent opens must
agree when publishing the pin. An explicit connector reconnect clears this
process-local inventory together with topic admission. This is not durable
authority to recreate a previously used group after a process restart.
A refused cursor is closed; if cleanup fails, both diagnostics are returned.
The cursor checks the same observed topic and group identity after polling,
before exposing bytes, and before committing its exact checkpoint. Any
failed observation permanently invalidates that cursor. This adds topic and
group metadata reads per delivered message and ACK. It is an observational
guard, not atomic broker fencing or a durable replay floor.

Metadata is an observed incarnation, not a cryptographic cluster identity,
broker-issued fencing token or evidence of retained deduplication state.
Metadata-preserving restore, history eviction, broker changes after the
last check, routing-algorithm changes and SDK reconnect races remain outside
this guarantee. The dedicated deterministic DLQ publisher has its separate
existing routing contract and is not covered by the new send checks. Source
regressions authored; compile and live Iggy tests pending.

## Enforced topic policy (source only)

`ConnectorConfig` carries per-topic message expiry, maximum topic size,
message durability and consumer-offset durability. Topology setup creates
topics with the requested replication factor and persisted durability,
reconciles mutable expiry/size settings, and fails closed when create-only
replication/durability differs. The admitted topic fingerprint includes the
effective broker policy so a policy change cannot reuse an old Outbox route
checkpoint silently. Zero expiry/size are represented by absent values rather
than the broker's server-default sentinel. Compilation and live-broker
verification remain pending.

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

### Strict paused group drain observation

Unlike initialization or running-group drain, the read-only paused drain
operation requires an existing group without members, complete retained
partition history, exact stored tail offsets (empty partitions require absent
offsets), and repeated matching observations of identities, offsets and tails.
It never joins a group or changes offsets. Publication and administration must
remain quiescent throughout the subsequent maintenance window. These are
observations, not a broker-issued fence or a replay floor. Live verification
remains pending.
