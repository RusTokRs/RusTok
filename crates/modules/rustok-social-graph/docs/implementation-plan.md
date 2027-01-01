# `rustok-social-graph` implementation gates

This is the live owner plan for tenant-scoped block, mute, directional follow,
durable commands, events, replay, maintenance, and approved projections.
Cross-module presentation policy remains coordinated by
`crates/modules/rustok-profiles/docs/implementation-plan.md`.

## Current state

`rustok-social-graph` owns relation persistence and synchronous privacy/follower
ports. Social Graph persistence remains authoritative for drift repair. Profiles,
Notifications, Index, search, and other projections must not read owner tables or
authorize from replicated relation state.

The source-complete path includes durable command receipts, bounded cleanup,
transactional sealed relation events, bounded owner replay, the approved generic
Index relation projection, Index-owned tenant schema registration, result-first
persistent Iggy consumption, typed exact-byte decode failures, connector-owned neutral
poison receipts, an opaque EventRuntime Iggy consumer capability, cursor-free domain
processing, default-off server lifecycle,
bounded projection/DLQ/receipt/ack retry, decoded-event and raw-delivery durable DLQ
recovery, deterministic UUIDv8 broker message IDs, graceful shutdown, enabled-worker
readiness, bounded per-consumer Prometheus telemetry, a read-only partition-qualified
consumer-position observer with completeness-gated total/max lag, and a count-only
neutral poison-receipt observer with stale-snapshot clearing.

The append-only migration tail now contains both decoded and neutral receipt
migrations. An opt-in PostgreSQL harness defines isolated-schema evidence for
concurrent neutral claim ownership, expired-lease reconciliation/fencing, collision rollback,
first-diagnostic retention, empty payloads, terminal recognition, and aggregate
inspection.

Compilation, source-verifier execution, PostgreSQL runtime execution, real-broker
deterministic-ID/deduplication and publish-confirmation behavior, observer reconnect/
TLS/auth, multi-replica position/receipt semantics, retention policy, and retained
runtime evidence remain maintainer-run or pending.

## Delivered owner relation contract

- PostgreSQL and SQLite migrations own one tenant/source/target/kind relation row.
- `SocialRelationKind::{Block, Mute, Follow}` defines canonical stored/event values.
- Source and target use tenant-composite integrity; self-relations are rejected.
- Relation revisions are positive and monotonic.
- `SocialGraphCommandPort` requires deadline, non-empty idempotency identity,
  actor/source ownership, target separation, canonical kind, and optional expected
  revision.
- `SocialGraphPrivacyReadPort` owns block/mute/follow policy reads.
- `SocialGraphFollowReadPort` exposes revision-bearing directional state.
- Follow batches are bounded to 100 unique targets and fail closed on owner errors.
- Profiles followers-only presentation always uses these owner ports.
- Verified 2026-12-22: the read-only privacy port and runtime handle are published by the nested `rustok-social-graph-ports` package; the root reexports the existing names. The portable unit case and two owner SQLite cases passed. A separate-database consumer test proves authoritative follow admission and immediate revocation. Server composition shares the selected owner with Profiles and Notifications; its provider-selection and readiness cases passed. Command and revision-bearing follow-state ports remain owner-local; no remote or full-module certification is implied.

## Delivered durable command receipts and maintenance

- Migration `m20260726_000003_create_command_receipts` owns versioned processing and
  completed receipts with tenant-scoped normalized idempotency identity.
- Receipt reservation, relation mutation, optional event append, response snapshot,
  completion, and commit share one transaction.
- Exact replay returns the committed response; identity reuse fails as
  `social_graph.idempotency_conflict`.
- Unsupported, incomplete, or corrupt receipts fail closed.
- `SocialGraphReceiptMaintenancePort` exposes service/system-only bounded dry-run/live
  cleanup ordered by `(completed_at, id)` with all candidates validated before delete.
- `rustok-social-graph-cli` exposes `social_graph receipt-cleanup`; tenant and positive
  retention days are mandatory, output is aggregate only, and no scheduler is enabled.

## Delivered transactional relation events and replay

- `rustok-events` owns sealed `social_graph.relation.state_changed` v1.
- Payload contains relation id, source/target user ids, canonical kind, active state,
  and revision only; tenant and actor remain envelope metadata.
- New relations and persisted active-state transitions publish through
  `TransactionalEventBus::publish_contract_in_tx` before shared commit.
- Receipt replay and exact persisted-state no-op publish no new live event.
- Event publication failure rolls relation and receipt back together.
- `SocialGraphRelationEventMaintenancePort` provides service/system-only tenant and
  exclusive-UUID-cursor replay with dry-run and page-atomic publication.
- Replay is at-least-once; consumers apply by relation id plus monotonic revision.
- Social Graph persistence remains authoritative for drift repair.

## Delivered approved Index contract and storage boundary

- `rustok-index` is the first named approved relation-event consumer.
- Feature `index` converts the sealed event to a non-localized generic schema and
  mutation without broker or database logic.
- Active state maps to upsert, inactive state to revisioned tombstone, relation id to
  entity identity, and relation revision to `source_version`.
- Feature `index-consumer` adds optional Events/Index/Outbox runtime dependencies;
  it no longer links the Social Graph owner directly to `rustok-iggy`.
- `SocialGraphIndexProjector` persists or exactly recognizes the tenant schema through
  Index-owned `PostgresSchemaRegistrationStore` before mutation apply.
- Registration is tenant-scoped, exact-version idempotent, monotonic, and fail-closed
  for contract drift, retired state, invalid tenant, unsupported backend, or storage
  failure.
- Social Graph imports no Index entities and never writes `index_schemas` directly.
- `PostgresMutationStore` atomically records inbox terminal state with projection state.
- `Applied`, `Duplicate`, and `StaleIgnored` are terminal durable outcomes.

## Delivered decoded-event DLQ receipt and broker-identity boundary

- Migration `m20260727_000004_create_index_dlq_receipts` owns immutable source identity
  and exact payload bytes for poison deliveries that already have trusted tenant and
  event identity.
- States are `reserved`, leased `publishing`, terminal `published`, and post-source-ack
  `acknowledged`. Publisher leases bound ownership observation but are not reclaimable
  after expiry; an ambiguous send requires operator reconciliation.
- `project_consumed` checks receipts before Index projection. Published receipts enter
  acknowledgement-only recovery; unfinished receipts remain retryable DLQ work.
- A versioned length-framed SHA-256 construction derives one RFC 9562 UUIDv8 from the
  immutable trusted receipt identity and exact payload.
- Retry count, time, publisher/lease identity, and random state are excluded.
- Exact-byte publication and durable `published` precede source acknowledgement.
- Ack failure after publication leaves a terminal receipt; redelivery retries ack only.
- Broker success followed by process/DB failure before `published` remains explicit
  confirmation ambiguity. A deterministic ID does not establish physical exactly-once.
- Historical rows are not fabricated; the migration backfill contract is `none`.

## Delivered typed raw poison terminalization boundary

- Events `ContractConsumer::receive_delivery` returns either a validated
  `ContractEventDelivery` or a typed `ContractDecodeFailure`; neither branch commits.
- The server completes owner-specific retention preparation, then opens
  the persistent group through `EventRuntime`. The opaque `ContractConsumer`
  remains in the server worker; the Social Graph processor receives only typed
  delivery values and never retains a cursor or connection.
- Decode/schema failures retain exact bytes, stream, topic, partition, offset, opaque
  acknowledgement metadata, bounded classification, and a deterministic connector
  delivery UUID without inventing tenant, actor, relation, or event identity.
- Connector migration `m20260728_000001_create_consumer_poison_receipts` owns the neutral
  result store. Delivery UUID/source-coordinate/payload collisions fail closed.
- Empty payload is valid. Error classification and observed attempt are retained as one
  first-observed diagnostic pair but are not immutable identity.
- Receipt states are `reserved`, leased `publishing`, `published`, and `acknowledged`.
- The worker checks an existing receipt before current DLQ policy. Existing selected
  work remains recoverable if creation of new DLQ decisions is later disabled.
- New undecodable deliveries remain uncommitted while no terminal policy is enabled.
- Exact-byte DLQ publication and durable `mark_published` precede source ack.
- Published redelivery is acknowledgement-only; post-ack `mark_acknowledged` is
  best-effort bookkeeping.
- Profiles privacy never reads or authorizes from this neutral receipt or broker state.

## Delivered persistent consumer, host lifecycle, and readiness

- Persistent group `rustok-social-graph-index` consumes the shared `domain` topic.
- Only `ContractEventPayload::SocialGraphRelation` reaches schema registration and
  mutation apply; unrelated validated sealed families are acknowledged without
  projection.
- Standalone `iggy` uses the durable Index inbox or DLQ receipt and broker
  cursor. It starts and delivers on a database without `sys_events`.
- On transitional `outbox_iggy`, startup registers the exact Social Graph event
  type with Outbox before opening the group. The Index inbox/projection or
  decoded DLQ receipt commits with the exact source-row acknowledgement.
  Schema-validation failures retain candidate envelope tenant, UUID, type and
  payload and release Outbox retention only after exact source-row comparison.
  Raw deserialization failures leave the legacy hold because they have no
  usable source identity.
- The host completes owner retention preparation before calling Events'
  `open_contract_consumer`; Social Graph then receives the opaque
  `ContractConsumer` handle and retains one outstanding cursor delivery.
- `project_consumed` owns decoded event processing and durable idempotency.
  `should_terminalize_to_dlq` preserves previously selected durable DLQ work.
  `publish_consumed_to_dlq` settles the owner receipt around an Events-owned
  physical publication callback.
- `acknowledge_consumed` checks the terminal receipt and Outbox retention
  obligation before invoking an Events-owned ACK callback.
- `prepare_decode_failure_acknowledgement` commits only a verified candidate
  Outbox source row; the server performs the physical cursor ACK through Events
  after the neutral poison receipt is durable.
- Execution is default-off until
  `RUSTOK_SOCIAL_GRAPH_INDEX_CONSUMER_ENABLED=true` and then requires a worker host
  plus effective `iggy` or transitional `outbox_iggy` delivery.
- `EventRuntime` privately retains the admitted `IggyConsumerRuntime`; the
  host context publishes only EventRuntime, not a raw `Arc<IggyTransport>`.
  Relay and consumers reuse the admitted connection and never start a second
  bundled broker process. Shutdown closes it through EventRuntime after workers
  drain.
- Projection, decoded DLQ, neutral receipt, raw DLQ, and source acknowledgement use
  bounded exponential backoff from reviewed event settings.
- After a durable Index or DLQ result, only acknowledgement is retried.
- Missing/stopped/invalid enabled worker state is critical in `runtime_guardrails` and
  reaches `/health/ready`. Disabled execution is not degraded.
- A missing/stopped count-only poison observer is degraded, not critical, and does not
  stop projection or source acknowledgement.

## Delivered durable-consumer observability

- `rustok-telemetry::runtime_consumer_metrics` registers one bounded shared collector
  in the process Prometheus registry rendered by `/metrics`.
- Delivery metrics cover terminal outcomes, bounded retries/failures, DLQ results,
  receive-to-ack duration, lifecycle, in-flight state, last success, and complete lag.
- Raw outcomes are bounded to `decode_dead_lettered` and
  `decode_dead_letter_recovered`; delivery-level facts are not labels.
- `SocialGraphIndexPositionObserver` reads all topic partitions and persistent group
  checkpoints without mutating offsets. Incomplete snapshots clear lag gauges.
- `SocialGraphIndexPoisonObserver` reads only
  `ConsumerPoisonReceiptInspector::summarize` for the fixed consumer group.
- Poison metrics expose fixed `total`, `reserved`, `publishing`,
  `expired_publishing`, `published`, and `acknowledged` states plus availability and
  snapshot time. Unavailable inspection and shutdown clear stale values.
- Failure logs contain bounded stable codes and omit storage error text.
- Tenant, event, relation, partition, offset, payload, broker ID, publisher identity,
  acknowledgement token, credentials, and raw error text are not metric labels.
- Metrics and observers never authorize, acknowledge, reclaim, repair, retain, or
  delete receipt state.

## Migration-order reconciliation

The platform migrator discovers both receipt migrations, their truthful backfill
contracts remain `none`, and the explicit append-only release-order tail now ends with:

1. `m20260727_000004_create_index_dlq_receipts`
2. `m20260728_000001_create_consumer_poison_receipts`

This preserves the previously published migration prefix. The reconciliation was
merged separately before the later health/evidence slices.

## PostgreSQL poison receipt evidence

The standalone Index consumer fixture
`index_raw_poison_postgres_iggy` passed three cases on PostgreSQL 16.13 and
external Iggy 0.10.0. On a schema without `sys_events`, an unacknowledged
projection was recognized as a duplicate after reopening the cursor. A decoded
event with a durable DLQ receipt was acknowledged after reopening without
another DLQ publication. Two raw poison cases verified
publication-before-acknowledgement and acknowledgement-only redelivery.
The run left no fixture schemas. The two SQLite `relation_outbox_sqlite`
cases also passed and covered owner rollback, no-op and exact replay.

The opt-in `consumer_poison_receipt_postgres` target:

- selects `RUSTOK_IGGY_CONNECTOR_TEST_DATABASE_URL` with `DATABASE_URL` fallback;
- skips without a PostgreSQL URL and contains no default credentials;
- creates and drops one unique schema per scenario;
- uses one connection per pool so session-local `search_path` is deterministic;
- uses independent pools for concurrent claim ownership;
- verifies one `Claimed` and one `Busy` result;
- verifies expired publishing claims require reconciliation, preserve the original
  publisher token, and cannot be claimed or settled by a replacement publisher;
- verifies UUID/source/payload conflicts roll back without rewriting the original row;
- verifies the winning reservation retains one atomic first-observed diagnostic pair;
- verifies reserved/published/acknowledged aggregate consistency and terminal redelivery.

Direct test SQL is limited to deterministic lease expiry and read-only diagnostics.
The harness and source guard are source-complete; no PostgreSQL run has been executed.

## Native consumer and receipt boundary (pass 2, 2026-12-25)

Base `cfb9768633`: the Events-owned sealed contract delivery, exact-byte poison,
retry settings, cursor lifecycle and read-only offline observer now live in
`rustok-events-embedded`. Host Events still owns profile mutation, global
retirement/release and worker admission. The owner wrapper delegates the same
native observer and callback traits; no public constructor for delivery/ACK
tokens was added. Host worker availability is independent of a native
consumer feature. Social Graph uses the native Events capability and the
existing `rustok-outbox-storage` receipt primitives, not the Events or Outbox
module runtime. The Index mutation schema DTOs now import `rustok-index-ports`;
Index runtime query, registration and mutation composition still need separate
operation-level migration. The server and Social Graph owner interfaces keep
their existing sealed cursor authority and CLI.

Refreshed CodeGraph shows 47 delivery callers, 19 offline owner settlement
callers, 5 subscription settlement callers, 9 native observer callers, 5 host
wrapper callers and the four admitted cursor call sites. The locked normal and
build dependency graph contains `rustok-events-embedded` and
`rustok-outbox-storage`, not `rustok-events-module` or `rustok-outbox`. Strict
layout now reports the remaining Index runtime rather than Events.

Full Events `profile-control` library check, Social Graph `--features
index-consumer --all-targets` check, 57 Social Graph library tests, 21 Events
host runtime tests, 16 native consumer tests and the new native-worker profile
regression passed; native all-features/all-targets Clippy is green. The two
stale live-broker fixture sources now compile using the real cursor and owner
processor with retained claim/mark/ACK ordering (no broker test execution is
claimed). Host storage/retention and Product refresh source guards pass. The
Iggy poison and Forum semantic-poison source guards retain exactly their
pre-existing failures, confirmed against HEAD source before this work.

The real isolated PostgreSQL 16.13 poison-choice fixture first exposed an
existing typed fail-closed ordering defect: a reserved or closed successor
queried the global journal release tables before checking local activation.
`bind_physical_route` now rejects an absent/closed/non-generation-2 local
successor before any global query; the exact global release check remains
mandatory for an activated candidate. The original PostgreSQL fixture then
passed 1/1, and 13 focused owner receipt regressions plus the all-targets check
passed again. No live Iggy broker/rebind or production readiness is claimed.

### Selected Index mutation projection — pass 2 (2026-12-25)

The live and replay-oriented Social Graph projector no longer constructs the
foreign Index mutation store, schema registration store or registry. Index
publishes `IndexMutationProjectionPort<T>` and its selected factory in the
existing portable ports package; the native Index owner binds the factory in
its runtime extension hook. The exact existing mutation delivery, validation
and storage error types are re-exported by Index without duplicating behavior.
The native factory binds the schema and source identity before any writes.
The host rejects missing runtime extensions or the absent factory before
route admission. No implicit provider fallback is used.

Index retains schema validation, tenant schema persistence, deduplication and
exact terminal receipt checks. Social Graph retains the caller transaction
for physical owner completion, the conditional Outbox ACK and rollback. The
selected factory is exercised through the real Index module registration in
the SQLite fixtures.

Two refreshed CodeGraph checks found eight references to the Social Graph
factory alias and six to the Index native factory, including three explicit
broker/host test fixtures. Generic trait implementation discovery returns
zero, so the actual implementation was checked directly and compiled; the
source guard prohibits owner-store construction by the consumer and verifies
transactional ordering. All 10 focused Social Graph consumer tests passed,
including wrong source/schema, exact duplicate, Outbox rollback and backfill.
The all-targets consumer build, selected server library check with
`--no-default-features --features mod-social_graph`, and Index source/schema
readiness, mutation storage, Product host and selected projection CI guards
passed. The historical DLQ, poison
observer, worker lifecycle and runtime-consumer source guards fail identically
against the previous HEAD; the existing mutation-route checker fails at the
same schema/catalog assertion. No fresh live broker or production readiness
claim is made.

Index is still a strict runtime dependency for the privacy query/shadow path
and replay/schema registration catalogs; those are separate remaining
migration operations.

### Selected structured Index privacy read — pass 2 (2026-12-25)

The exact existing typed query and projected page DTOs, shape validation and
six query-domain tests now belong to `rustok-index-ports`; the native Index
runtime re-exports the same types. `IndexStructuredQueryReadPort` is selected
from the already materialized canonical query runtime by the server. It
returns bounded readiness, storage, budget and invalid-contract errors instead
of exposing native planner/compiler/decoder errors and SQL diagnostics. No
new network endpoint, query provider, or planner was introduced.

Social Graph privacy and shadow no longer import Index runtime types. Pair
and batch checks validate exact source/target/kind projections, nil or malformed
identities, duplicate result fields or batch targets, and unexpected paging
metadata; a reversed pair is valid only for blocks. The shadow still returns
the authoritative owner result in all four operations, including projection
failure and timeout. Existing tenant and source actor checks are retained.

Two refreshed CodeGraph passes show eight references to the portable trait,
one native implementation, one test fake, two production consumer methods and
one server composition caller. The six portable DTO tests, two native selected
adapter tests and twelve privacy/shadow tests passed, along with the selected
server library check (`--no-default-features --features mod-social_graph`).
Associated query decoder,
localized query, aggregate ordering, text filter and privacy source guards
passed; the latter now runs in Index CI. The remaining Index runtime import
is the source/schema registration path, not the privacy reader.

### Selected schema and replay publication — pass 2 (2026-12-25)

`IndexSourcePublicationRegistrar<E, C>` now binds the existing Index schema,
replay factory and event route catalogs through one typed selected publication.
The caller supplies the exact schema, source, event domain and source
constructor; the canonical Index owner derives the owner slug from
`ModuleRuntimeExtensions::registering_module_slug`. Three independent staged
catalog values are committed only after every registration succeeds. A
missing provider, missing trusted scope or already-materialized runtime fails
closed. Native source materialization uses the existing canonical bounded
scan/load timeout and exact event registry validation. The original tenant
filter, stable source/replay identity and keyset pagination are unchanged.

Social Graph's normal/build Cargo tree now has no Index, Events or Outbox
runtime owner, only their portable/native selected capabilities (Index ports,
Events embedded and Outbox storage). Index runtime remains a dev-only test
fixture. Strict FBA layout passes for Social Graph, and a fresh 39-owner
structural inventory reports 38 passes with only the separately maintained
Workflow layout failing. Locked metadata across 70 owners reports 92 distinct
portable and 26 runtime declaration pairs from 12 owners; none originate from
Social Graph. This is not a declaration that all cross-owner operations or
deployment profiles are verified.

Two final CodeGraph traversals on an up-to-date index show three registrar
references, three native registration references, two owner registration
callers (module hook and fail-closed test), one selected source-constructor
caller and one canonical native factory implementation. Generic alias
lookup and the `Arc<dyn IndexSource>` implementation are not fully resolved
by CodeGraph; both were independently checked in source and executed tests.
A manual sync briefly reported a database lock; the existing daemon
subsequently resolved every pending change without resetting the index.

All 61 Social Graph library tests and 8 native Index factory tests passed,
plus the selected Distribution schema/replay/event materialization regression
(1/1) and selected server library and Social Graph all-targets checks.
Locked normal/build trees were inspected independently for `server`, `index`
and `index-consumer`.
A duplicate event route after a candidate schema/factory registration is
proven not to leak either staged entry; the exact host-derived owner survives
source/event materialization. The previous stale mutation-route guard has
been updated to check the real selected publication and host-owned
commit-before-ack chain and now passes, along with schema registry, call
timeout, privacy and Index CI guards.

## Remaining Social Graph scope

1. Execute and retain the PostgreSQL neutral receipt harness, including server version,
   command/environment evidence, repeated concurrent ownership, and schema cleanup.
2. Execute decoded receipt and schema-registration concurrency/rollback/retention
   scenarios against PostgreSQL.
3. Extend the broker fixtures to cover deterministic UUID headers, same-partition
   retry, connection loss and reconnect, injected acknowledgement failure,
   host shutdown and restart, observer snapshot and reconnect, and multi-replica
   ownership.
4. Exercise broker success followed by receipt-mark loss with deduplication disabled,
   enabled, capacity-evicted, and expired.
5. Decide whether production requires monitored Iggy deduplication, a broker
   transaction, or a DB-owned DLQ/outbox relay before stronger duplicate guarantees.
6. Validate lag and poison aggregates under concurrent publication, missing checkpoints,
   expired claims, TLS/auth failures, rebalancing, and multiple replicas before alerts.
7. Corrupt/delete projection state and prove bounded owner replay/rescan repair while
   Profiles privacy remains on authoritative owner ports.
8. Define decoded/raw receipt retention and reconciliation before deletion; retain
   cleanup CLI dry-run/live evidence, including the raw-deserialization Outbox hold.
9. Define operator reconciliation for pre-registration broker backlog whose Outbox
   source rows were pruned without a terminal owner receipt; startup backfill now
   covers applied Index inbox and published/acknowledged DLQ receipts, while cursor
   retries may backfill only after verifying an exact terminal owner receipt.
10. Review every other remote consumer that reads Outbox-published topics and decide
    whether it requires source retention; register and bridge only those that do.
11. Retain receipt/event concurrency, replay-window, rollback, telemetry, storefront,
    privacy, and operational packets.
12. Continue friendship lifecycle, directory/follow UX, lists, block/mute management,
    and moderation/admin repair.

## Receipt retention and rollout contract

- Automatic cleanup remains disabled.
- Cleanup applies to completed receipts only; never delete `processing` receipts.
- Application rollback and recovery retain the receipt table and rows.

## Verification

```bash
cargo fmt --all -- --check
RUSTFLAGS="-Dwarnings" cargo check -p rustok-telemetry --all-targets
cargo test -p rustok-telemetry -- --nocapture
RUSTFLAGS="-Dwarnings" cargo check -p rustok-events --all-targets
cargo test -p rustok-events --test social_graph_contracts -- --nocapture
RUSTFLAGS="-Dwarnings" cargo check -p rustok-index --all-targets
cargo test -p rustok-index schema_registration --lib -- --nocapture
node scripts/verify/verify-index-schema-registration.mjs
RUSTFLAGS="-Dwarnings" cargo check -p rustok-iggy --all-targets
cargo test -p rustok-iggy contract_decode_failure --lib -- --nocapture
node scripts/verify/verify-iggy-contract-decode-failure.mjs
RUSTFLAGS="-Dwarnings" cargo check -p rustok-iggy-connector --features iggy,migrations --all-targets
cargo test -p rustok-iggy-connector --features migrations consumer_poison_receipt -- --nocapture
cargo test -p rustok-iggy-connector --features migrations consumer_poison_inspection -- --nocapture
RUSTOK_IGGY_CONNECTOR_TEST_DATABASE_URL='postgresql://…' cargo test -p rustok-iggy-connector --features migrations --test consumer_poison_receipt_postgres -- --nocapture
node scripts/verify/verify-iggy-consumer-poison-receipts.mjs
node scripts/verify/verify-iggy-consumer-poison-inspection.mjs
node scripts/verify/verify-iggy-consumer-poison-postgres-evidence.mjs
node scripts/verify/verify-iggy-consumer-position.mjs
RUSTFLAGS="-Dwarnings" cargo check -p rustok-social-graph --features index-consumer --all-targets
cargo test -p rustok-social-graph --features index-consumer index_consumer::tests -- --nocapture
cargo test -p rustok-social-graph --features index-consumer index_dlq_receipt::tests -- --nocapture
cargo test -p rustok-social-graph --features index-consumer index_dlq_message_id::tests -- --nocapture
RUSTFLAGS="-Dwarnings" cargo check -p rustok-server --features mod-social_graph --all-targets
cargo test -p rustok-server social_graph_index_worker --lib -- --nocapture
cargo test -p rustok-server runtime_guardrails --lib -- --nocapture
node scripts/verify/verify-social-graph-index-consumer.mjs
node scripts/verify/verify-social-graph-index-runtime-consumer.mjs
node scripts/verify/verify-social-graph-index-worker-lifecycle.mjs
node scripts/verify/verify-social-graph-index-dlq-receipts.mjs
node scripts/verify/verify-social-graph-index-poison-observer.mjs
node scripts/verify/verify-runtime-consumer-metrics.mjs
node scripts/verify/verify-social-graph-command-receipts.mjs
node scripts/verify/verify-social-graph-receipt-cleanup.mjs
node scripts/verify/verify-social-graph-receipt-cleanup-cli.mjs
node scripts/verify/verify-social-graph-relation-outbox.mjs
node scripts/verify/verify-social-graph-relation-event-replay.mjs
node scripts/verify/verify-profiles-storefront-boundary.mjs
rustok-cli social_graph receipt-cleanup --tenant-id <uuid> --retention-days 30 --limit 100 --dry-run
```

These commands remain maintainer-run and were not executed manually while publishing
this slice.

## Selected Iggy poison owner guard (2027-01-01)

Social Graph implements the portable
[ConsumerPoisonClaimGuard](../../rustok-iggy-connector/ports/src/poison_receipt.rs)
over the caller's existing transaction. Both physical positive-result
and owner receipt checks preserve the connector fence order and return
the exact admitted group/stream/topic/partition/offset/bytes. The host
composes the actual connector receipt store with that guard; Social Graph
no longer accepts or builds a native connector store in the consumer API.
The host count-only observer uses the selected Iggy inspection contract,
including group-bound zero counts and bounded reads. Other native offline
reconciliation and owner-choice operations are not yet migrated.
The physical poison-choice PostgreSQL fixture compiled against the
borrowed selected guard; the real server profile compiled. Native/portable
regressions verify substituted guard admission leaves no receipt, and
foreign empty-group observation cannot authorize metrics.

## Selected reverse physical source fence (2027-01-01)

Live Social Graph Index preparation requires the selected portable
`ConsumerPoisonSourceFencePort`. The host publishes it only with validated
Iggy Connector installation; absence prevents live admission. Both positive
projection and owner poison reservation invoke one exact physical-coordinate
check on the caller's original transaction before owner receipt/Index locks.
The native connector owns the existing common advisory lock and neutral
receipt check. The returned coordinate must match group/stream/topic/
partition/offset before any owner effect. The offline-only receipt store
does not reconstruct a missing live fence. Per-group offline reconciliation
and its native receipt store import remain open.
Physical choice and journal rebind PostgreSQL/Iggy fixtures, both raw
poison fixtures and real server profile compiled. The selected reverse
coordinate validation is covered by portable tests; no live broker
acceptance is claimed.

## Selected per-group receipt authority (2027-01-01)

Social Graph's physical receipt store requires the selected Connector
group binding. Live route admission, both offline settlement adapters,
preflight, drain observations and successor admission/release consult
exact group history, pending and boundary proofs on the same borrowed
transaction; owner receipt locks and transaction order remain unchanged.
The historical adapter and successor adapter select the authority
separately from durable DTOs and retain exact SQL comparisons. The
standalone operator source-route command is now composed in the existing
`rustok-server` host package under the unchanged executable name
`rustok-social-graph-source-route`, with `mod-social_graph` required;
the module itself has no native connector runtime dependency.
The physical poison-choice, journal rebind and both raw poison fixture
targets, real server and relocated operator binary compiled. Dedicated
source guards and all seven baseline comparisons passed without new
errors. No integration broker execution claimed.
