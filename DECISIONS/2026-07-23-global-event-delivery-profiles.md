# Global event delivery profiles

- Date: 2026-07-23
- Status: Accepted

## Context

The old event configuration exposed independent transport, relay-target, and
fallback switches through tenant-scoped platform settings. That made a global
runtime topology appear tenant-configurable, allowed impossible combinations,
and could suggest that Iggy was optional even when selected.

## Decision

RusToK has exactly two global event-delivery profiles:

- `outbox` for transactional single-node delivery and the default
  profile;
- `outbox_iggy` for transactional Iggy-backed high-throughput or multi-process
  delivery.

The desired profile is stored in a singleton global table, not in tenant
`platform_settings`. Saving a profile never hot-swaps the running transport;
an operator performs a controlled restart to activate it. The API exposes both
the active and desired profile.

`outbox_iggy` is accepted only after server-side validation of the Iggy
deployment configuration. The UI presents a configuration dialog when that
precondition is absent, and the backend rejects a bypassed request. No profile
contains Iggy credentials or endpoints; those remain owned by the
`iggy_connector` capability configuration.
There is no direct-Iggy profile and no fallback from `outbox_iggy` to local
delivery.

## Consequences

- A lightweight production installation can use `outbox` without Iggy.
- Local development and test environments use `outbox`; no fallback path
  is part of the platform.
- Production Iggy failures are explicit at startup instead of silently changing
  delivery semantics.
- Operators must include a controlled restart after profile changes.
- Tenant settings APIs cannot mutate global event delivery.

## Durable fanout recovery (source only)

This section describes the former server fanout. The
[independent Iggy decision](./2026-12-03-independent-iggy-event-delivery.md)
defines the current server startup and delivery contract.

The relay pins a delivery route per event before invoking any target
or wrapper. An incompatible route refuses delivery before external I/O; review
and drain pending/DLQ events before changing profiles or broker routing.
The server external-Iggy fanout records primary acceptance in a separate
short SQL transaction under the exact live claim and open dispatch intent.
On retry, a committed checkpoint skips the primary call and retries local
delivery. A crash between broker acceptance and checkpoint commit is still
ambiguous and can redeliver. The original event UUID remains the broker ID.
The same route also pins whether local delivery was required when fanout
first reached its validated registry. A mismatch fails closed.

Local handlers, cache rotations and other process-local effects are not
skipped on the basis of another host's success. Bundled Iggy is deliberately
not eligible for primary skipping because the configured local path is not
proof of shared durable broker identity. External configuration fingerprint
covers credential-free endpoint routing, protocol/TLS domain, stream and
serialization, not remote broker identity or retention. Replacing a broker
behind the same endpoints requires reviewed recovery; never reuse a route
checkpoint against a different broker. The standalone broker-only relay has
a distinct route from the server fanout; do not run different route owners
against the same pending queue. Generic library targets use an unclassified
route unless the host explicitly supplies a stable one.

The route and checkpoint share the event retention lifecycle, including DLQ
replay; replay does not silently discard confirmed evidence. Old relay
binaries must be stopped/drained before migration
`m20261127_000205_create_outbox_delivery_checkpoints`. No SQL transaction
spans broker I/O. This is not an exactly-once guarantee, a complete
per-handler receipt system, or a proof that the broker retained an accepted
message. Source regression tests are authored, not executed.

A changed bound route is a terminal pre-publication validation failure:
move directly to DLQ and release the exact claim without creating a new
dispatch intent. Retrying cannot change the immutable route; a charged
pending retry without an open intent violates the event-state guard.
Preserve the original checkpoint and attempt history. Reconcile the
deployment route before explicit DLQ replay. Regression source is unrun.
Checkpoint-enabled primary publication refuses without its relay task scope;
the test-only uncheckpointed transport retains ordinary direct behavior.
The server regression exercises local failure, relay reconstruction and
confirmed-primary skipping with a transport double (not a live broker).

## Last-effect dispatch admission (source only)

A relay task installs an event-ID-scoped admission fence through the neutral
`rustok_core::events` transport boundary. Before the target is invoked, and
again after Iggy producer setup immediately before direct send, the fence
checks the exact pending source snapshot, live SQL lease and open attempt.
The server fanout also checks before entering each required local delivery
leg, including a leg reached after skipping a confirmed primary. A shared
monotonic deadline bounds the awaited transport and every admission check;
SQL locks are released before invoking external or local delivery. The event
row is reserved without synthetic row updates; PostgreSQL reserves its write
relation mode and row NOWAIT, SQLite reserves the writer with a zero-row UPDATE.
A refusal before target entry closes the exact intent as not_started when
still owned; after target entry failures remain uncertain. The event UUID
and existing primary-confirmation semantics do not change.

The fence is task-local, does not propagate into spawned work, and does not
change direct non-relay caller behavior. Adapters must await their effect,
not detach publication. This is a last-controllable-boundary check, not a
broker-issued fencing token: a pause after the check, SDK internal retries,
already transmitted messages, asynchronous handler execution, broker
replacement and loss of broker deduplication history remain possible.
No claim of exactly-once delivery or cancellation of a remote effect is made.
Regression sources are authored, including expired deadline, wrong event ID,
lost claim and fanout restart; compilation and live-broker evidence are pending.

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

## Standalone primary acceptance continuity (source only)

The standalone external-Iggy target uses the same durable primary acceptance
helper as embedded fanout, with local_required=false, for root and sealed
contract events. It reobserves the admitted broker topology even when a
checkpoint skips the send. A committed primary checkpoint survives a failed
final SQL acknowledgement and relay reconstruction; a compatible retry skips
the broker send. Successful settlement checks that the checkpoint remains
unchanged across event and attempt writes, rolling back on mismatch.
Abandoned intents still consume the shared retry budget; an exhausted budget
requires reviewed DLQ recovery. No new route format or database migration.
A crash before checkpoint commit remains ambiguous. Broker ID deduplication
is conditional on the deployed broker artifact, its active policy, cache
capacity/expiry and restart continuity. The offline Iggy recovery-window
assessment is not runtime admission evidence and cannot authorize safe
redelivery or imply exactly-once. Do not infer delivery from a missing
checkpoint. Regression sources exercise failed SQL ACK, claim recovery,
checkpoint reuse and settlement rewrite rollback; tests remain unrun.
