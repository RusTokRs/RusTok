# rustok-iggy-connector implementation plan

## Current state

`rustok-iggy-connector` owns low-level bundled/external connection lifecycle,
publish/subscribe I/O, connector metadata, scoped acknowledgement tokens, connector
settings persistence, and the neutral durable result store for broker deliveries that
cannot be decoded into trusted event identity.

The external connector opens one SDK consumer-group cursor that receives and commits
the exact pending message offset. Bundled mode starts the module-packaged Iggy process
and delegates all I/O to the same real SDK path as external mode; no in-memory broker is
implemented. The public mode contract is exactly `bundled | external`. External startup
validates configured addresses in order and bounds the initial SDK connection attempt
to three seconds per address. Topology setup uses the admitted SDK connection before
the transport becomes ready. The connected SDK client retains its reconnect policy.

The local executable is an opt-in deployment asset. The Leptos and Next admin
pages distinguish unsupported, missing, disabled, pending restart and active
local brokers. Enabling an installed broker stages bundled mode and preserves
previously saved external settings. Saving external mode also checks the SDK
connection before persistence. The default Compose stack omits its separately
managed broker. See [optional local broker deployment](README.md#optional-local-broker).

Feature `migrations` registers `m20260728_000001_create_consumer_poison_receipts` and
exposes `ConsumerPoisonReceiptStore`. The receipt is neutral because malformed bytes
have no trusted tenant or domain event identity. Its immutable identity binds one
deterministic connector delivery UUID to consumer group, stream, topic, partition,
offset, and exact payload, including an empty payload. Source coordinates are unique;
another UUID, coordinate set, or payload fails closed. The first bounded error code and
observed delivery attempt are retained as diagnostics, but later classification/retry
drift does not redefine connector identity.

Receipt states are `reserved`, leased `publishing`, terminal `published`, and
post-source-commit `acknowledged`. The store performs no broker publication, DLQ routing,
source acknowledgement, authorization, or policy selection. A publishing claim
does **not** become publishable again merely because its lease expired:
`reserve_and_claim` reports `ReconciliationRequired` for an expired
`publishing` receipt. This is a read-time outcome, not an added persisted
state, so no schema change is needed. The original publisher can still commit
`published` if its broker send eventually succeeds.

An ambiguous DLQ transport failure keeps the `publishing` receipt intact:
server consumers must not call `release_claim` or immediately retry that
external side effect. The original broker offset remains unacknowledged.
After process loss, an unresolved receipt requires explicit reconciliation
with the effect owner; this change does not implement an operator recovery UI,
prove broker-level deduplication or promise exactly-once delivery. The
read-only aggregate inspector already exposes expired-publishing counts.


The concurrent claim-failure fallback reads the SQL-derived
`publishing_claim_expired` column from `QueryResult` **before** decoding the
public `ConsumerPoisonReceipt`. The neutral receipt intentionally does not
carry publisher or lease fields, so reading SQL metadata after decoding would
be a Rust type error. The source guard checks this ordering; the PostgreSQL
expiry scenario tests the preserved `ReconciliationRequired` behavior.
The source fix and guard were authored without running compiler or tests.

`ConsumerPoisonReceiptInspector` provides one read-only aggregate snapshot for a
validated consumer group. It exposes only total, reserved, publishing, expired-
publishing, published, and acknowledged counts. Unknown/corrupt states fail closed when
the known-state sum differs from total, and an expired-publishing count cannot exceed
publishing. The inspector never returns delivery identifiers, source coordinates,
payloads, classifications, publisher identities, or timestamps and performs no claim,
repair, retention, deletion, publication, or acknowledgement action.

The Social Graph Index owner/server path composes both durable recovery and read-only
observation. The worker constructs `ConsumerPoisonIdentity`, recognizes an existing
receipt before applying current DLQ policy, reserves/claims new work, publishes exact
bytes through `rustok-iggy`, persists `published`, commits the source cursor, and then
records `acknowledged` as best-effort bookkeeping. A separate observer polls only the
inspector aggregate and exports bounded Prometheus counts. Observer failure clears stale
metrics and never stops projection.

The explicit platform append-only migration tail includes both
`m20260727_000004_create_index_dlq_receipts` and
`m20260728_000001_create_consumer_poison_receipts`, preserving the previously published
migration prefix.

An opt-in PostgreSQL integration harness creates a unique schema per scenario and
applies connector migrations directly. Four source-complete scenarios cover independent
concurrent claim connections, expired-lease reconciliation fencing, collision rollback,
first-diagnostic retention, empty payloads, terminal recognition, and aggregate
inspection.

A retained execution contract now locks the exact Cargo commands, required cases,
source-hash set, metadata fields, and canonical evidence path. A clean-commit runner
collects bounded PostgreSQL/toolchain metadata and writes an evidence packet atomically
only after every required case succeeds. The packet is intentionally absent until a
maintainer executes the runner; PostgreSQL runtime proof remains open.

## FFA/FBA boundary

- FFA status: `in_progress`
- FBA status: `in_progress`
- Structural shape: `core_transport_ui`
- Leptos uses native `#[server]` functions as its primary path and keeps GraphQL in
  parallel. The Next surface consumes the same GraphQL query and mutation.
- The connector owns singleton settings persistence, bundled artifact availability,
  readiness validation, secret-safe external credentials, cursor facts, neutral
  raw-poison result persistence, and bounded read-only receipt aggregates.
- Runtime mode changes remain restart-boundary operations; no hot swap or implicit
  fallback is implemented.

## Boundary and dependencies

- Owner: event transport connector/control-plane.
- `rustok-iggy` owns serialization and transport policy and supplies a deterministic
  connector delivery UUID plus exact bytes after decode/schema failure.
- Consumer workers own retry limits, DLQ publication choice, and source acknowledgement
  ordering; the connector receipt only records durable result progress.
- Error kind and delivery attempt are retained first-observation diagnostics, not
  connector identity fields.
- The receipt contains no tenant, decoded event, actor, claims, locale, credentials,
  acknowledgement token, or authorization state.
- Aggregate inspection is consumer-group scoped, count-only, and read-only. Alert
  thresholds, reconciliation decisions, repair, and retention remain operator policy outside
  this crate.
- Telemetry consumes aggregate values only. It cannot call receipt transition methods or
  derive labels from delivery-level facts.
- Profiles and Social Graph must never authorize from this receipt, its aggregate
  inspection, metrics, or any broker state.
- PostgreSQL evidence is opt-in through
  `RUSTOK_IGGY_CONNECTOR_TEST_DATABASE_URL` with `DATABASE_URL` fallback. Tests use
  unique schemas and contain no default credentials, shared-table truncation, or
  database creation/deletion.
- Direct test SQL is limited to deterministic lease expiry and read-only diagnostics;
  production receipt transitions are exercised through the public store API.
- Retained execution requires a clean commit, unchanged source hashes, exact contract
  commands, one unambiguous PostgreSQL server version, and all required test cases.
- Retained packets never store the database URL, host, database name, credentials, raw
  test output, delivery identity, source coordinates, or payload. Raw output is reduced
  to SHA-256 plus byte count.
- The server enables feature `migrations` explicitly when it composes the neutral store;
  runtime availability does not rely on transitive feature unification.
- Existing source guard: `node scripts/verify/verify-iggy-connector-source.mjs`.
- Receipt/first-consumer guard:
  `node scripts/verify/verify-iggy-consumer-poison-receipts.mjs`.
- Aggregate inspection guard:
  `node scripts/verify/verify-iggy-consumer-poison-inspection.mjs`.
- Owner observer/metrics guard:
  `node scripts/verify/verify-social-graph-index-poison-observer.mjs`.
- PostgreSQL harness guard:
  `node scripts/verify/verify-iggy-consumer-poison-postgres-evidence.mjs`.
- Retained execution guard:
  `node scripts/verify/verify-iggy-consumer-poison-retained-evidence.mjs`.

## Delivered results

1. **Exact connector cursor ownership.** One cursor owns receive and exact scoped commit via `ConnectorAckToken`.
2. **Neutral durable poison result boundary.** PostgreSQL/SQLite DDL, private immutable
   source identity, empty/exact-byte retention, UUID/source collision validation,
   first-diagnostic retention, leased publication claims, terminal recognition, and
   bounded stable errors are source-complete.
3. **No invented domain ownership.** The receipt does not require or synthesize tenant
   or event identity and has no authorization side effect.
4. **First approved receipt consumer.** The Social Graph Index worker composes typed
   decode failure, receipt recovery/claim, exact-byte publication, durable
   published-before-ack ordering, and best-effort acknowledgement bookkeeping without
   adding broker or domain policy to this crate.
5. **Read-only operational inspection.** One bounded consumer-group query reports
   known-state and expired-lease counts, rejects corrupt aggregate state, and exposes no
   delivery-level facts or mutation side effects.
6. **Append-only release order.** Both receipt migrations extend the explicit platform
   tail without rewriting the previously published prefix.
7. **Count-only owner observability.** A separate server observer exports fixed receipt
   states, snapshot availability, and snapshot time; unavailable inspection clears stale
   gauges and leaves recovery behavior unchanged.
8. **PostgreSQL evidence harness.** Four opt-in isolated-schema scenarios cover concurrent
   ownership, expired-lease reconciliation fencing, collision rollback, first-diagnostic retention,
   empty payloads, terminal redelivery, and aggregate consistency without claiming an
   executed runtime result.
9. **Retained PostgreSQL execution contract.** An environment metadata test, clean-commit
   runner, atomic evidence writer, source/output digests, and strict verifier define how
   runtime proof becomes retainable without storing credentials or delivery-level facts.

## Next results

1. **Verify real Iggy SDK receive and commit.** Prove validated and malformed delivery,
   exact publish-before-ack ordering, acknowledgement-only redelivery, reconnect, exact
   commit, publication failure, restart, and multi-replica behavior in bundled and
   external environments.
2. **Execute and retain PostgreSQL receipt evidence.** Run
   `capture-iggy-consumer-poison-postgres.mjs` from a clean commit, review the generated
   packet, verify it, and commit the canonical evidence JSON. Repeat execution when any
   bound source hash changes. Source coverage and capture tooling exist; runtime execution
   remains owner work.
3. **Extend PostgreSQL evidence to multi-replica observer behavior.** Prove aggregate
   consistency during concurrent claims, lease expiry, terminal transitions, and
   observer polling without adding mutation policy to inspection.
4. **Harden lifecycle failure behavior.** Define reconnect/backoff, authentication, TLS,
   existing-topology validation, batching, and shutdown semantics without simulated
   fallback.
5. **Retain operational evidence.** Exercise count-only metrics, unavailable snapshot
   clearing, expired-lease diagnosis, publication ambiguity, and acknowledgement-only
   recovery. Keep alert thresholds, reclaim, repair, and retention as explicit reviewed
   policy rather than storage side effects.
6. **Complete packaging evidence.** Prove bundled distributions install the pinned
   server artifact and external-only distributions omit it.

## Verification

- Contract tests cover every public use case.
- `node scripts/verify/verify-iggy-connector-source.mjs`
- `node scripts/verify/verify-iggy-consumer-poison-receipts.mjs`
- `node scripts/verify/verify-iggy-consumer-poison-inspection.mjs`
- `node scripts/verify/verify-social-graph-index-runtime-consumer.mjs`
- `node scripts/verify/verify-social-graph-index-worker-lifecycle.mjs`
- `node scripts/verify/verify-social-graph-index-poison-observer.mjs`
- `node scripts/verify/verify-iggy-consumer-poison-postgres-evidence.mjs`
- `node scripts/verify/verify-iggy-consumer-poison-retained-evidence.mjs`
- `cargo test -p rustok-iggy-connector --features migrations consumer_poison_receipt -- --nocapture`
- `cargo test -p rustok-iggy-connector --features migrations consumer_poison_inspection -- --nocapture`
- `RUSTOK_IGGY_CONNECTOR_TEST_DATABASE_URL='postgresql://…' cargo test -p rustok-iggy-connector --features migrations --test consumer_poison_receipt_postgres -- --nocapture`
- `RUSTOK_IGGY_CONNECTOR_TEST_DATABASE_URL='postgresql://…' node scripts/evidence/capture-iggy-consumer-poison-postgres.mjs`
- `RUSTFLAGS="-Dwarnings" cargo check -p rustok-iggy-connector --features iggy,migrations --all-targets`
- `RUSTFLAGS="-Dwarnings" cargo check -p rustok-telemetry --all-targets`
- `RUSTFLAGS="-Dwarnings" cargo check -p rustok-server --features mod-social_graph --all-targets`
- Bundled/external Iggy integration evidence for receive, scoped ack, reconnect,
  TLS/auth failure, poison publication/recovery, inspection, metrics, and shutdown.

Tests, Cargo commands, formatting, verifiers, database scenarios, and real-broker
scenarios remain maintainer-run and were not executed in this slice.

## References

- [Crate README](../README.md)
- [Module documentation](./README.md)
- [Iggy transport plan](../../rustok-iggy/docs/implementation-plan.md)
- [Poison observer runbook](../../rustok-social-graph/docs/index-poison-receipt-observer.md)
- [Iggy integration reference](../../../../docs/references/iggy/README.md)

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

Persistent group cursors now re-observe their pinned topic before and after
SDK initialization, after each successful poll before exposing bytes, and
before the exact checkpoint commit. Observation failure invalidates the cursor
rather than continuing from an advanced SDK-local position. Compilation and
live broker restart/recreation regression evidence remain open.

Metadata is an observed incarnation, not a cryptographic cluster identity,
broker-issued fencing token or evidence of retained deduplication state.
Metadata-preserving restore, history eviction, broker changes after the
last check, routing-algorithm changes and SDK reconnect races remain outside
this guarantee. The dedicated deterministic DLQ publisher has its separate
existing routing contract and is not covered by the new send checks. See the
[live broker verification](README.md#observed-broker-topic-incarnation).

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
See the [verified routing cases](README.md#stable-partition-routing-authority).


## Enforced broker topic policy (source only)

The connector now receives exact per-topic retention and durability settings
through `ConnectorConfig.topic_options`. Startup explicitly creates the stream
and topics, applies mutable message-expiry/size settings, and verifies the
configured replication factor plus message and consumer-offset durability.
The default is persisted durability for both messages and offsets. Existing
topics with incompatible create-only replication/durability values fail
closed; mutable retention changes are applied and re-read before admission.
The observed topic incarnation includes a stable policy fingerprint, so
broker policy drift invalidates the admitted Outbox route.

A missing policy entry means no expiry, unlimited size, and persisted
durability. Zero is rejected as an ambiguous broker sentinel; callers use
absent values for unbounded settings. Compilation, source guards, and live
broker verification remain pending.

## Selected Iggy connector settings (2027-01-01)

The defining `rustok-iggy-connector-ports` package publishes existing control
DTOs, operator interface and a portable singleton settings port. Events
retains platform/profile selection, secret resolution scoped to the owner
tenant, normalized form validation, and active-versus-desired comparison.
The serving host chooses the real native provider after manifest admission;
installed but withdrawn settings authority fails closed. Core-only hosts
never read connector settings or resolve credentials.

The native owner performs read and serialized update/readback, preserving
the external secret reference and owner across bundled-mode saves. The provider
validates exact actor, tenant, singleton and admitted update; a suppressed
write cannot return success. Read and write deadlines are bounded, but
started mutation settlement is not cancelled. These are transaction-local
update proofs, not durable command replay. The owner owns SDK validation
and bounded connect/close probe, with no topology mutation. The selected
in-process adapter converts the existing IggyConfig using the canonical
ConnectorConfig conversion; resolved passwords never enter stored DTOs.
GraphQL and Leptos control adapters consume the defining portable DTOs.

Events still imports native Iggy Connector for neutral poison receipts and
offline reconciliation. No root removal is claimed in this slice. The
locked inventory is 71 owners, 48 portable packages, 62 manifest requirements,
101 public edges and five owner-root pairs.

Verification: 163 scoped Rust cases passed (105 Events profile-control,
57 native Connector, one portable), four ignored. Installed withdrawal and
foreign singleton fail before storage/probe; foreign readback actor refuses
a bundled save. The actual SQLite owner preserves the previous external secret
owner and reference; a suppressed SQL update is refused and leaves the
original settings unchanged. The portable projection also rejects a changed
retained reference, exact foreign secret-owner admission and singleton
substitution. Strict Connector FBA layout, locked table, portable purity,
SSR dependency graph without native Connector/SDK, Events host-storage,
Connector source, Outbox FBA, runtime-order and cache source guards pass.
The host-global authority guard retains exactly two baseline HEAD markers
for Events delivery configuration read; the broader poison receipt guard
retains exactly six baseline markers for the existing migrations feature and
Social Graph calls. No regression introduced; next poison-receipt cut must
reconcile its in-scope markers. No live broker or deployed acceptance.

Locked offline compilation also passed for the isolated `rustok-iggy-connector-admin`
SSR library and `rustok-server --no-default-features --features mod-forum,mod-social_graph`
library plus `event_bus_runtime_guard` test target (compiled, not executed).

## Selected neutral poison receipt runtime (2027-01-01)

The neutral source identity, states, stable errors, publication UUID function,
lookup/claim evidence and `ConsumerPoisonReceiptPort` are defined in
[rustok-iggy-connector-ports](../ports/src/poison_receipt.rs), with no SQL or
SDK dependency. The native store is the sole persistence implementation.
It validates the exact SQL row and the requested identity, including absence;
the same reservation transaction retains the first diagnostic, wins the
existing physical-source advisory lock/owner guard, claims the row, reads
back the actual publisher and validates its proof before commit. Events
rejects a substituted identity, publication ID, state or publisher before
acknowledgement/publication; it sends with the proven first diagnostic.
No automatic replay is allowed for expired/uncertain publishing claims.
The owner-specific borrowed-transaction guard, aggregate inspection and
offline rebind/reconciliation are separate remaining native capabilities.

Scoped verification: 183 Rust cases passed (four ignored), including exact
claim publisher/diagnostic, substituted terminal identity and absent lookup
proof. Strict Iggy Connector FBA lint, locked contract-table inventory,
portable dependency isolation and the dedicated neutral poison source guard
passed. Six wider historical Forum/Social Graph source/evidence verifiers
retain exactly their HEAD failures (13, 8, 34, 3, 1, 1); no new regressions.
The Connector PostgreSQL evidence target and all three affected Social Graph
PostgreSQL/Iggy fixture targets compiled with locked offline Cargo; the real
Forum/Social Graph server profile and its event runtime guard and both Forum
poison fixture targets compiled as well. No live PostgreSQL, Iggy broker, or
deployed acceptance is claimed.

## Selected poison inspection and owner claim guard (2027-01-01)

The count-only aggregate and read authority are defined in
[portable inspection](../ports/src/poison_inspection.rs), with the same
canonical group validator used by receipt identity. The one native aggregate
query remains in Iggy Connector. Exact group binding (including an absent
group), checked sum, known states and expired-claim subset are verified
before returning metrics. The server host explicitly selects the observer
for the installed connector only; absence reports unavailable, and each
read has a bounded independent deadline. No inspection can claim or mutate
receipts.

The [owner claim guard](../ports/src/poison_receipt.rs) now uses a generic
borrowed transaction and returns the exact admitted physical identity.
Social Graph exports its own selected guard, not a connector store factory;
the host binds it to the one native neutral receipt store. The connector
retains its common advisory source fence and calls the guard before neutral
receipt locks. A substituted admission fails before reservation. Offline
global and per-group reconciliation plus the reverse owner-choice fence
still use native Connector storage and are the remaining root cut.

Scoped verification: 186 Rust cases passed (four ignored), including native
selected empty-group observation and a substituted owner guard that leaves
no reservation. Strict FBA, locked edge inventory, portable dependency
isolation and all three dedicated inspector/receipt/observer source guards
passed. Six wider historical source/evidence guard results remain identical
to HEAD (13, 8, 34, 3, 1, 1). Live PostgreSQL/Iggy execution remains pending.
The native Connector PostgreSQL receipt fixture, Social Graph physical
poison-choice PostgreSQL fixture and the real server `mod-forum,mod-social_graph`
profile including event runtime guard compiled with locked offline Cargo.

## Selected global reconciliation and reverse source fence (2027-01-01)

[Portable transaction contracts](../ports/src/poison_transaction.rs) define
before-release and after-release global reconciliation, with typed exact
phase/group/tail proof and a borrowed physical reverse source fence.
The native `NativeConsumerPoisonTransaction` uses the sole connector-owned
SQL path. Both global phases acquire the existing receipt write-exclusion
lock and check READ COMMITTED visibility, inactive RLS and fully acknowledged
terminal rows before reading inventory; before-release refuses target
group history and after-release refuses fallback to historical tails for
any current group (including pristine groups). No schema or broker
quiescence behavior is changed. The reverse fence retains the exact
advisory lock and neutral-choice check ahead of either owner receipt
or Index mutation locks.

Events requires the selected reconciliation port for its offline coordinator
and verifies the exact proof before further source/route settlement. Social
Graph live preparation receives the selected reverse fence from the host;
its two owner-choice paths share one exact coordinate validator. Explicit
withdrawal cannot authorize projection or an owner poison claim. Remaining
native dependency is Social Graph's per-group offline receipt history,
write exclusion and drain-boundary queries exposed through Events embedded.

Scoped verification: 188 Rust cases passed (four ignored). The portable
regressions bind reconciliation phase and complete group/tail evidence,
including a pristine target, and reject substituted reverse coordinates.
Strict FBA, locked table, dedicated receipt/inspection/observer and
selected Index projection source guards passed. Seven wider historical
source guards retain exactly their HEAD failures (13, 8, 34, 3, 1, 1, 10);
no new failures were introduced. Live broker/PostgreSQL evidence remains
pending.
The Connector PostgreSQL receipt fixture (including new first-release
selection cases), Social Graph physical poison-choice and journal rebind
fixtures plus both raw-poison fixtures compiled with locked offline Cargo.
The real Forum/Social Graph server profile and the event runtime guard
compiled. No live PostgreSQL or Iggy execution is claimed.

## Selected per-group receipt checks and Events root removal (2027-01-01)

The [per-group contract](../ports/src/poison_transaction.rs) binds inventory
write exclusion, history, pending terminal state and observed group/stream/
topic/partition-tail requests to exact results on the caller's transaction.
A foreign absent result or substituted boundary is rejected by the shared
binding. The sole native `NativeConsumerPoisonTransaction` owns the SQL;
offline checks preserve the original table exclusion and now check complete
READ COMMITTED/RLS visibility and terminal bookkeeping consistently with
global reconciliation. History is a read, not a lock or broker proof.
Social Graph selects the same group authority for route admission,
offline drain, history and successor checks. The host's offline adapter
keeps the immutable successor DTO separate from selected authority.

Events and Events embedded no longer re-export the native connector
receipt store or declare Iggy Connector in normal/build dependencies.
Native connector remains dev-only for explicit fixtures; the real broker
transport legitimately links native infrastructure through `rustok-iggy`.
The locked table is 71 owners / 48 ports / 102 portable imports / 4
owner-root pairs (all four historical Flex schema dependencies). The
operator source-route binary is a host entry point in `rustok-server`,
retaining one executable name and all existing commands; no duplicate
module executable or implicit native provider was introduced.

Scoped verification: 189 Rust cases passed, four ignored. The shared
group-proof regression rejects substituted absent-history results,
wrong result kinds and altered pristine partition tails. Dedicated
source guards and strict FBA pass; seven wider historical source checks
retain exactly their HEAD failures (13, 8, 34, 3, 1, 1, 10), with zero new
errors. No live PostgreSQL, broker or deployed acceptance claimed.
The affected Social Graph PostgreSQL/Iggy poison-choice, journal rebind
and both raw-poison fixture targets compiled with locked offline Cargo.
The real server profile `mod-forum,mod-social_graph`, event runtime guard
and the relocated operator binary compiled under that profile.
