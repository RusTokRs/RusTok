# Documentation `rustok-iggy-connector`

`rustok-iggy-connector` is the connection abstraction layer for the Iggy transport
stack. It owns bundled/external mode switching, connection lifecycle and
low-level message I/O. `connect_broker` selects and connects the broker for
Events delivery. Install/migration-only consumers may omit the SDK:
private broker connection and topology state is compiled only with the
`iggy` feature, and the SDK-free connector rejects connection/publication. For dedicated I/O against an already-running broker,
`BrokerSession` supports group positions, offset-based polling without commits,
and direct publication to a specified partition. The Iggy transport chooses
the partition and message identity for deterministic DLQ publication.
During a drain the connector lists the persisted consumer groups and their
broker IDs on the admitted topic. The Events journal uses this inventory to
check each group's paused cursor against the topic boundary.

Host-side configuration reads and Events profile admission use structural
validation. Saving external settings in either admin client also runs a bounded
SDK connection and authentication check before persistence. The check does not
create topics. The settings screen reports readiness for the active configuration
after startup has connected and admitted the broker topology.

## Optional local broker

The default `docker compose up -d` starts the stack without Iggy. To run a
separately managed broker for external mode, use `docker compose --profile iggy up -d`.

The [target installation workflow](../../../../DECISIONS/2026-07-23-iggy-bundled-single-node-deployment.md#decision)
requires explicit operator confirmation and a connector-owned broker artifact.
The current UI only shows manual provisioning instructions; it cannot yet
queue an installation that delivers the executable. An external connection
does not provision a local broker. Neither operation changes the Events
delivery profile.

For local mode, install a compatible Apache Iggy 0.10 `iggy-server` executable on
the RusToK host in `PATH` or at the configured `settings.rustok.events.iggy.bundled.executable`
path. In a container, mount the executable read-only and mount the configured
broker data directory writable by the RusToK process user. The default executable
name is `iggy-server` and the default data directory is `./data/iggy-v010`.

Open **Events → Iggy → Local Iggy → Enable module** after installation. The
same settings panel is available on the **Iggy Connector** page. Save the Iggy
profile in Events and restart the server to activate it. In local mode the
connector starts and authenticates to the local process during boot. Bundled
addresses are normalized to the IPv4 loopback listener that the native child
actually binds. TCP and enabled HTTP ports must be free before spawning.
On Linux the connector also checks that the listening socket belongs to the
managed child before and after authentication; unproven listeners fail closed.
Other supported native platforms use port preflight and child-liveness checks
without claiming OS-level socket ownership. A configured external broker uses
external mode instead. Once the
PostgreSQL journal is bound, changing to a different broker route requires
reconciliation, and returning to Outbox requires a reverse cutover. See the
[Events operating guide](../../../../apps/server/docs/event-transport.md).

## Purpose

- publish the canonical connector contract for the Iggy-based transport stack;
- keep bundled/external mode switching and lifecycle management in a separate crate;
- provide `rustok-iggy` and other potential consumers with a unified low-level connector surface.

## Scope

- `IggyConnector`, `ExternalConnector`, `BundledConnector`, `ConsumerCursor`;
- `ConnectorConfig`, `PublishRequest`, `MessageSubscriber`, `SubscriberMessage`, `SubscriberMessageMetadata`, `ConnectorAckToken`, `ConnectorError`;
- `IggyConnectorControl`, its secret-safe settings DTOs, and readiness snapshot;
- connection lifecycle, mode abstraction and low-level publish/subscribe contracts;
- external startup tries each configured TCP address in order, allowing up to
  three seconds per initial connection before trying the next address. The
  connected SDK client retains its normal reconnect policy;
- creates the configured stream/topics on the broker when transport topology
  setup requests them, using the supplied partition and replication settings;
- real external consumer-group cursors via the Iggy SDK; a cursor keeps receive
  and offset acknowledgement on the same backend consumer and permits only one
  outstanding delivery. Each receive issues a fresh opaque token, so another
  cursor or an earlier delivery at the same broker position cannot acknowledge
  the current delivery. A failed commit retains the pending token for a retry.
  The SDK uses manual commits. Await `ConsumerCursor::shutdown`
  before closing its transport when a worker stops. This releases broker membership
  and leaves any delivery that the owner did not acknowledge available for redelivery.
  When a process dies abruptly, the broker reclaims membership when the session ends;
- no ownership over transport-level serialization, DLQ, replay and topology policy;
- connector metadata includes only low-level facts (`stream`, `topic`, `partition`, optional `offset`, `message_id`, `delivery_attempt`, opaque `ack_token`) and does not define retry/DLQ/replay rules;
- `ConnectorAckToken` centralizes the Iggy SDK cursor token seam, and subscribers check scope tokens before acknowledgement without adding transport policy.

## Paused consumer-group initialization

Capture the boundary after the previous delivery route has stopped publishing.
The coordinator must verify that the old route completed the events through
that boundary and keep the target group paused throughout initialization. The
boundary binds the group identity, topic incarnation and the exact partition
tails. An empty partition contributes no cursor write, including when its
reported current offset is zero.

The connector joins the existing group on a dedicated connection, waits for
its sole assignment and reads each reviewed tail with manual commits. It
commits the broker-issued checkpoints, leaves the group and reads the positions
back. A retry of the same boundary accepts positions already stored at the
expected offset. Stop on a changed tail, group, history or conflicting offset.
Keep consumer groups and topics in place while a boundary is pending.

## Durable poison-delivery publication receipts

The connector's neutral poison receipt records immutable broker delivery
identity scoped to its consumer group, and fences the external DLQ publication.
The physical UUID is unchanged across groups. New claims persist a distinct
stable group-scoped broker publication UUID; the migration preserves the
original physical UUID as publication identity for existing receipts.
A claim changes from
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

Receipt reads project the partition and delivery attempt count as `BIGINT` on
both supported databases. This keeps initial readback, conflict checks and
acknowledgement on the same decoder.

Release, publication settlement and source acknowledgement state transitions
match the immutable delivery UUID and exact payload bytes as well as the
consumer group and source coordinates in the atomic update. A conflicting
identity cannot mutate an existing receipt.

## Administration

Events selects the deployment-wide delivery profile. Both admin clients embed
the connector settings when the operator chooses Iggy. The connector
owns the choice of a bundled broker or external connection. Bundled mode requires
an installed server artifact. External mode accepts addresses with ports,
username, TLS settings, and the password secret reference. The same connector
serves the accepted standalone Iggy profile.
The dedicated operator pages are `/modules/events/connector` in Leptos and
`/dashboard/iggy-connector` in Next.js. Both are available through the Events
capability while the broker is disabled. The API checks host authority when
loading or changing configuration.

## Integration

- used by `rustok-iggy` as a low-level connection layer;
- must remain a separate connector crate without transport/business semantics;
- the deployment-scoped extension reports the non-toggleable `Core` trait kind;
  its manifest runtime remains `extension`, not a tenant module classification;
- the server reads the extension's package entrypoint and UI metadata from the
  manifest without requiring it in the static `ModuleRegistry`;
- any changes to connector contracts must be synchronized with `rustok-iggy` docs and runtime expectations;
- disabled SDK support fails configuration explicitly and cannot supply a
  persistent consumer group.
- the module-owned migration persists only connection metadata and secret
  references; the host adapter resolves values through `rustok-secrets`.
- the bundled process uses the Apache Iggy 0.10 runtime and sets `IGGY_PATH`
  to its configured data directory. The default `./data/iggy-v010` starts
  separately from the legacy 0.9 directory. An explicitly configured path
  must contain data written by the installed server version.

## Verification

- targeted compile/tests for connector configuration, mode switching, request building and error handling;
- integration tests are needed when changing the real SDK/lifecycle path;
- structural verification for the boundary between connector and transport crate;
- no-compile guardrail for the current lifecycle seam: `node scripts/verify/verify-iggy-connector-source.mjs`.

## Related documents

- [README crate](../README.md)
- [Implementation plan](./implementation-plan.md)
- [Documentation of `rustok-iggy`](../../rustok-iggy/docs/README.md)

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

The [external broker integration test](../../rustok-iggy/tests/integration.rs)
passed on Iggy 0.10.0 with a refusing first address. Opening the same route
again preserved its fingerprint. After the test replaced its topic, the
previous route rejected publication and a fresh route could publish to it.

## Stable partition routing authority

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
The fixed routing vectors and the reviewed-offset integration case passed.
The latter ran with both connector modes and two partitions on Iggy 0.10.0.
