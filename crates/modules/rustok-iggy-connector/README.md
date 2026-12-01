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

## Docs

- [CRATE_API.md](CRATE_API.md)
- [Module docs](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
- No-compile source guardrail: `node scripts/verify/verify-iggy-connector-source.mjs` from the repository root
- [Platform docs index](../../../docs/index.md)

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
incarnations; embedded and standalone Outbox use distinct version-2 route
keys. Embedded fanout verifies the admitted topology even when primary
publication is skipped on a committed checkpoint. Drain/reconcile all
previously bound version-1 events before upgrading; route mismatch is
quarantined, not silently rewritten or resolved by ordinary DLQ replay.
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
`tenant_partition_index` function, with routing version
`siphash13-zero-utf8-ff-mod-v1`: SipHash-1-3 with keys (0, 0), over the exact
UTF-8 partition-key bytes followed by byte 0xff, then unsigned 64-bit digest
modulo the nonzero configured partition count. The result is a zero-based SDK
partition index; one-based connector receipt/log numbering is a separate
projection. Tenant UUID keys retain the existing canonical string encoding.
The pinned siphasher dependency is already present in the lockfile. No
standard-library Hash/DefaultHasher behavior is part of the new wire contract.
The mapping is intended to preserve existing deployments using Rust's
SipHash-1-3/str encoding; older or different mappings are not inferred.
Fixed regression vectors cover UUIDs, UTF-8, multiple counts and zero count.
The legacy public calculate_partition helper delegates to the same authority
but retains its zero-count compatibility return; real send rejects zero.

The effective Outbox route fingerprint now includes the explicit algorithm
version and is version 3 (embedded server and standalone keys remain distinct).
Drain or reconcile V1/V2-bound pending and failed events before rollout; do not
rewrite checkpoints or assume that an unknown historical hash is equivalent.
Unbound rows can use V3 without rewriting their UUID. A partition count change
still requires coordinated reconciliation. This is not a migration of broker
messages or consumer offsets, nor a proof of historical ordering/deduplication.

The deterministic poison-DLQ path intentionally retains its separate
numeric UUID modulo mapping (one-based connector number), with explicit
zero-count rejection and fixed vectors. It is not changed to tenant routing.
Source tests added; compilation, live Iggy tests and old/new deployment
equivalence verification remain pending.
