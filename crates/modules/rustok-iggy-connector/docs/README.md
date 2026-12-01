# Documentation `rustok-iggy-connector`

`rustok-iggy-connector` is the connection abstraction layer for the Iggy transport
stack. It owns bundled/external mode switching, connection lifecycle and
low-level message I/O, without taking away transport-level semantics from `rustok-iggy`.

Host-side configuration checks use
`ExternalConnectorConfig::validate_connection_settings` before reporting
external connection settings as configured. This is a structural check, not
a broker authentication or reachability probe.

## Purpose

- publish the canonical connector contract for the Iggy-based transport stack;
- keep bundled/external mode switching and lifecycle management in a separate crate;
- provide `rustok-iggy` and other potential consumers with a unified low-level connector surface.

## Scope

- `IggyConnector`, `ExternalConnector`, `BundledConnector`, `ConsumerCursor`;
- `ConnectorConfig`, `PublishRequest`, `MessageSubscriber`, `SubscriberMessage`, `SubscriberMessageMetadata`, `ConnectorAckToken`, `ConnectorError`;
- `IggyConnectorControl`, its secret-safe settings DTOs, and readiness snapshot;
- connection lifecycle, mode abstraction and low-level publish/subscribe contracts;
- external startup tries each configured TCP address in order and fails only
  after every candidate fails; it does not silently discard configured peers;
- creates the configured stream/topics on the broker when transport topology
  setup requests them, using the supplied partition and replication settings;
- real external consumer-group cursors via the Iggy SDK; a cursor keeps receive
  and offset acknowledgement on the same backend consumer and permits only one
  outstanding delivery;
- no ownership over transport-level serialization, DLQ, replay and topology policy;
- connector metadata includes only low-level facts (`stream`, `topic`, `partition`, optional `offset`, `message_id`, `delivery_attempt`, opaque `ack_token`) and does not define retry/DLQ/replay rules;
- `ConnectorAckToken` centralizes the Iggy SDK cursor token seam, and subscribers check scope tokens before acknowledgement without adding transport policy.

## Durable poison-delivery publication receipts

The connector's neutral poison receipt records immutable broker delivery
identity, and fences the external DLQ publication. A claim changes from
`reserved` to `publishing` before the external send. A lost broker response,
process exit or expired `publishing` lease does **not** prove no publication
occurred: expired claims now return `ReconciliationRequired`, never re-claim
automatically. A late response from the original publisher may still mark
`published` and allow broker source acknowledgement.

The server leaves the source offset uncommitted and retains the publishing
receipt on ambiguous DLQ errors. A stable broker message UUID provides
identification but is not, by itself, durable exactly-once proof. Explicit
operator/effect-owner reconciliation is still required for interrupted
publishing attempts; no automatic arbitrary receipt reset is authorized.
See [the runtime decision](../../../../DECISIONS/2026-11-12-durable-side-effect-recovery.md).

## Integration

- used by `rustok-iggy` as a low-level connection layer;
- must remain a separate connector crate without transport/business semantics;
- the deployment-scoped extension reports the non-toggleable `Core` trait kind;
  its manifest runtime remains `extension`, not a tenant module classification;
- any changes to connector contracts must be synchronized with `rustok-iggy` docs and runtime expectations;
- disabled SDK support fails configuration explicitly and cannot supply a
  persistent consumer group.
- the module-owned migration persists only connection metadata and secret
  references; the host adapter resolves values through `rustok-secrets`.

## Verification

- targeted compile/tests for connector configuration, mode switching, request building and error handling;
- integration tests are needed when changing the real SDK/lifecycle path;
- structural verification for the boundary between connector and transport crate;
- no-compile guardrail for the current lifecycle seam: `node scripts/verify/verify-iggy-connector-source.mjs`.

## Related documents

- [README crate](../README.md)
- [Implementation plan](./implementation-plan.md)
- [Documentation of `rustok-iggy`](../../rustok-iggy/docs/README.md)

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
