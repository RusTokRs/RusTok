# rustok-telemetry implementation plan

## Current state

`rustok-telemetry` owns shared tracing, OpenTelemetry, the process Prometheus
registry, and neutral instrumentation helpers. `apps/server` composes process-wide
bootstrap; modules and runtime workers own metric meaning, bounded label values,
alert thresholds, and runbooks.

The shared runtime-consumer collector covers throughput, terminal outcomes, retries,
bounded failures, DLQ publication, processing duration, lifecycle, in-flight
state/timestamps, last success, and broker-backed consumer lag.

Consumer lag is accepted only from a partition-qualified snapshot that reads every
topic partition and its persistent group checkpoint. The collector publishes snapshot
time, partition count, completeness, and bounded `total`/`max` lag aggregations.
Incomplete snapshots clear lag values and set completeness to zero so stale lag cannot
be mistaken for a current observation.

The separate `consumer_poison_metrics` collector now exposes one count-only neutral
receipt snapshot for a bounded durable consumer. It publishes fixed states `total`,
`reserved`, `publishing`, `expired_publishing`, `published`, and `acknowledged`, plus
snapshot availability and timestamp. Inspection failure or observer shutdown clears
all counts and timestamp so stale values cannot appear current.

The dedicated `rbac_invalidation_metrics` module exposes process-level durable and
applied authorization-generation state, signed lag, watchdog health and bounded
recovery counters. It is registered in the same canonical process registry. RBAC and
`apps/server` retain ownership of generation semantics, recovery decisions, alert
thresholds and the incident runbook.

No runtime-consumer, poison-receipt or RBAC invalidation metric uses tenant, user,
role, permission, session, OAuth client, event, relation, partition, offset, payload,
delivery UUID, publisher identity, acknowledgement token, credential, cache key or
raw error-message values as labels. Lag is never inferred from event age, processing
duration, one delivered offset, a local cursor counter or Redis state.

## Boundary

- Owner: platform observability.
- Process-wide tracing initialization happens once. The native server initializes full
  telemetry only when it owns the subscriber and metrics separately otherwise.
- The crate owns one Prometheus registry, OTel/tracing wiring, and neutral bounded
  collector helpers.
- Domain/runtime owners choose stable metric meanings, bounded semantic values, alert
  thresholds, and operational response.
- Runtime collectors register through `register_runtime_collector`; statically known
  bounded collectors register through the same initialization path. A second global
  registry is forbidden.
- Dynamic identities, raw positions, payloads, claims, credentials, storage causes,
  and unbounded error values are forbidden as metric labels.
- Metrics provide observations only. They never acknowledge, reclaim, repair, delete,
  retain, authorize, invalidate snapshots, advance generations or select delivery
  policy.

## Delivered result: bounded runtime consumer metrics

- `runtime_consumer_metrics::ensure_registered` installs one cloneable collector in the
  initialized process registry.
- Delivery metrics expose received and terminally acknowledged outcomes, stage retries,
  stable-code failures, DLQ results, receive-to-ack duration, starts/terminations,
  in-flight state/start time, and last success.
- Position metrics expose:
  - `rustok_runtime_consumer_position_snapshot_timestamp_seconds`;
  - `rustok_runtime_consumer_position_partition_count`;
  - `rustok_runtime_consumer_position_complete`;
  - `rustok_runtime_consumer_lag{aggregation="total|max"}`.
- Lag labels remain bounded to consumer identity and the fixed aggregation set; partition
  and offset remain snapshot values rather than labels.
- A complete snapshot requires every partition to have an exact lag. Empty partitions
  contribute zero; missing/incoherent checkpoints make the snapshot incomplete.
- Worker termination clears in-flight gauges while preserving the last success and last
  position snapshot for incident diagnosis.
- The existing `/metrics` registry renders all series automatically.
- Static verification guards names, label sets, completeness clearing, broker-backed
  snapshot origin, DLQ ordering, and acknowledgement-only recovery.

## Delivered result: count-only poison receipt metrics

- `consumer_poison_metrics::ensure_registered` installs a separate bounded collector in
  the same process registry.
- `rustok_runtime_consumer_poison_receipts{consumer,state}` reports only six fixed
  aggregate states.
- `rustok_runtime_consumer_poison_snapshot_available` distinguishes a real all-zero
  snapshot from unavailable storage inspection.
- `rustok_runtime_consumer_poison_snapshot_timestamp_seconds` identifies the latest
  successful snapshot and resets to zero when unavailable.
- Counts saturate at the Prometheus signed gauge range instead of wrapping.
- The Social Graph Index owner observer supplies only connector-validated aggregates,
  uses one fixed consumer label, logs bounded stable failure codes, and leaves
  projection active on inspection failure.
- Alert thresholds and any reclaim, repair, or retention response remain external
  reviewed operator policy.

## Delivered result: bounded RBAC invalidation metrics

- `rbac_invalidation_metrics::register` installs eight statically known metric families
  in the existing process registry.
- Gauges expose durable database generation, locally applied generation, signed
  durable-minus-applied lag and watchdog running state.
- A positive lag represents pending catch-up, zero represents an applied checkpoint and
  a negative lag represents database regression below the monotonic process checkpoint.
- Counters expose durable-generation database read failures, watchdog restarts,
  recovery actions and process-wide permission snapshot clears.
- The only vector label is `reason`; values are selected by the canonical worker from
  bounded sets such as `panic`, `unexpected_exit`, `runtime_replaced`, `initial_sync`,
  `generation_advanced` and `generation_regressed`.
- The collector performs no database reads, cache operations or worker supervision. The
  existing `apps/server` watchdog supplies observations and remains the only recovery
  path.
- Unit coverage locks signed lag behavior and registration of all metric families.
- `scripts/verify/verify-rbac-invalidation-observability.mjs` guards registry
  composition, forbidden labels, canonical worker wiring, RBAC operator documentation
  and cycle cursor synchronization.

## Next results

1. **Prove bootstrap and shutdown behavior in every host mode.** Cover native server,
   CLI compatibility, OTel enabled/disabled, metrics disabled, repeated initialization,
   dynamic collector registration, poison observer shutdown, RBAC watchdog shutdown,
   and graceful exporter shutdown.
2. **Harden the shared metrics contract.** Add focused coverage for duplicate/concurrent
   registration, disabled telemetry, collector rendering, bounded labels, incomplete
   snapshot clearing, poison snapshot unavailability, RBAC generation saturation and
   worker termination with an unacknowledged delivery.
3. **Retain live lag and receipt evidence.** Verify every-partition Iggy snapshots,
   concurrent broker movement, missing checkpoints, observer reconnect, PostgreSQL
   aggregate consistency, expired leases, TLS/auth failure, RBAC Redis outage/restart,
   missed publication and multi-replica semantics before promoting operational gates.
4. **Align module instrumentation with operations.** Validate representative modules and
   `/metrics` against a small correlation/service-health convention without moving
   domain semantics or runbooks into this crate. RBAC still needs one retained incident chain
   connecting evaluator decision, relation state, cache snapshot, durable
   generation and recovery action.

## Operation measurements

- [ ] For the [first installed sale](../../../../docs/roadmaps/platform-delivery.md#functional-mvp),
  trace actual SeaORM calls before adding instruments. Check what existing
  duration and error helpers observe. Measure SQL count, total time,
  repeated query shapes, slow transactions, lock waits and pool pressure
  for one bounded operation. Record gaps separately from zero activity.
- [ ] Compare one inventory row with a full page including journal links.
  Establish a query budget from observed behavior, then add a consumer
  regression that detects per-row queries. Keep operation names bounded.
  Never publish raw SQL, values, user or tenant identifiers in metrics.
  Test concurrent requests for attribution leaks and disabled telemetry.

### First Digital Case owner-query fixture

Source review: the public inventory request uses the Digital Keys controller
and `Vault::units`, which performs one bounded joined read of unit, batch and
invoice rows (100 visible rows plus a cursor sentinel). Both Admin inventories
deduplicate their page's receipt and issue references before sending a separate
`accountingDigitalKeyLinks` GraphQL request. The Accounting resolver admits
the reader and both enabled modules, then invokes the journal service. Its
nonempty `digital_key_journal_links` request uses one CTE/window query, with a
maximum of 200 references and per-reference link caps. These are source facts,
not executed query counts. The existing `record_db_query_duration` and
`record_db_query_error` are explicit recording helpers (no automatic owner SQL
hook); the read-path helper records only the steps its caller supplies.
Neither measures these owner reads on its own.

The [Digital Case Query Budget](../../../../.github/workflows/digital-case-query-budget.yml)
CI runs one exact real owner case per package on each of SQLite and a
disposable PostgreSQL 16 service. The stock fixture receives
100 distinct one-unit batches and approves 100 receipts before observing reads;
the Accounting fixture posts 100 receive and 100 issue journals before
observing links. Each case measures one row (two journal references) and a
100-row page (200 journal references), then repeats the same reads. The
SeaORM 2.0.4 callback records executed query count, elapsed query time and
failure only; the test also records owner-call wall time. Each result must
contain one observed successful query and the exact returned stock or journal
identities, never a mock or an inferred query count. SQL statements, values,
key material, tenant identities and correlation IDs are not retained; only
eight bounded numeric budget observations, two attribution records per
backend and the revision are uploaded.
Each PostgreSQL job has its own fresh CI database and fixture identity. The
ignored PostgreSQL case requires explicit opt-in, connects only to the fixed
loopback fixture (never an ambient runtime URL), and verifies the expected
database, role, schema and empty public tables before applying owner migrations.
It is the same measured read fixture with no host or production data.

[Run 51858474911](https://github.com/RusTokRs/RusTok/actions/runs/51858474911)
on `74b6ae53c39c0749ff42b33a00ea16b2c8bbae2e` passed both exact cases
(one passed, zero failed and zero ignored each). All eight observations
reported one executed query and zero query failures. Both jobs uploaded
bounded evidence and passed their scoped format checks.

| Owner read | Workload | First SQL / wall (µs) | Repeat SQL / wall (µs) |
| --- | ---: | ---: | ---: |
| Digital Keys | 1 row | 280 / 385 | 217 / 327 |
| Digital Keys | 100 rows | 894 / 1603 | 704 / 1394 |
| Accounting | 2 references and links | 544 / 665 | 488 / 627 |
| Accounting | 200 references and links | 4946 / 5867 | 4539 / 5353 |

[Run 51860562494](https://github.com/RusTokRs/RusTok/actions/runs/51860562494)
on `acd96130e25bf2a84cd2a1b74e9799778277bc1c` passed all four exact
cases (one passed, zero failed and zero ignored per invocation), both
bounded evidence uploads and scoped formatting. All sixteen observations
reported one executed query and zero failures, now including disposable
PostgreSQL 16 with the same actual owner fixtures.

| Backend / owner read | Workload | First SQL / wall (µs) | Repeat SQL / wall (µs) |
| --- | ---: | ---: | ---: |
| SQLite / Digital Keys | 1 row | 159 / 236 | 107 / 197 |
| SQLite / Digital Keys | 100 rows | 517 / 1067 | 434 / 970 |
| SQLite / Accounting | 2 references and links | 605 / 759 | 559 / 700 |
| SQLite / Accounting | 200 references and links | 5269 / 6332 | 4543 / 5434 |
| PostgreSQL / Digital Keys | 1 row | 689 / 836 | 261 / 433 |
| PostgreSQL / Digital Keys | 100 rows | 1549 / 2034 | 1530 / 1979 |
| PostgreSQL / Accounting | 2 references and links | 1478 / 1806 | 771 / 1300 |
| PostgreSQL / Accounting | 200 references and links | 9726 / 10734 | 8798 / 9758 |

### Concurrent callback attribution

The same CI now also observes three interleaved owner read futures from
independent clones of one original, unobserved SeaORM connection handle.
The first callback must observe one successful query; the second must
observe two, and the previously used sequential callback must observe none.
A third clone is deliberately left unobserved and executes three successful
reads for a distinct empty tenant; it must not contaminate either measured
callback or return the first tenant's data. This tests the actual reader
wrapper separation rather than merely counting tasks. PostgreSQL permits
three pool connections; SQLite retains one serialized connection with
concurrent request futures. Each owner/backend pair emits one bounded
attribution record after the assertions. This confirms neither global
telemetry-disabled configuration nor installed host request attribution.
[Run 51862056496](https://github.com/RusTokRs/RusTok/actions/runs/51862056496)
on `04ac9801ad8f452fa55ad54e1f516c322726960a` passed all four exact
owner/backend cases (one passed, zero failed and zero ignored per
invocation), scoped formatting and both bounded evidence uploads. All
four attribution records reported first callback 1, second callback 2,
three unobserved reads and zero errors; the sequential callback stayed
empty and the second tenant received no foreign results. All sixteen
repeated budget observations remained one successful query each.
With the new three-connection PostgreSQL fixture, full repeat reads
observed 2759 µs SQL / 3521 µs wall for Digital Keys and 8360 / 9130 µs
for Accounting. These are independent observations, not a comparison of
identical hardware or a new latency threshold.

These are isolated owner-service baselines, with setup outside the timings
and first/repeat reads on already initialized fixtures. Neither measures cold
connections, authorization, external network, mounted UI,
cross-request attribution, pool pressure or lock waits. The two jobs are
separate fixtures, not a combined request latency or a p95 estimate.
No production instrumentation or latency threshold is added from these
observations; installed/repeated workload measurements and
global telemetry-disabled configuration and mounted request attribution remain open.

## Verification

- Contract tests cover every public use case.
- `cargo test -p rustok-telemetry`
- `cargo test -p rustok-telemetry rbac_invalidation_metrics`
- `RUSTFLAGS="-Dwarnings" cargo check -p rustok-telemetry --all-targets`
- `cargo test -p rustok-server --lib rbac_invalidation_generation`
- `node scripts/verify/verify-rbac-invalidation-observability.mjs`
- `node scripts/verify/verify-runtime-consumer-metrics.mjs`
- `node scripts/verify/verify-iggy-consumer-position.mjs`
- `node scripts/verify/verify-social-graph-index-worker-lifecycle.mjs`
- `node scripts/verify/verify-social-graph-index-poison-observer.mjs`
- `scripts/verify/verify-architecture.sh`
- Targeted `/metrics`, bootstrap, registration, snapshot, shutdown and recovery tests.

These commands remain maintainer-run and were not executed manually in this slice.

## References

- [Crate README](../README.md)
- [Module documentation](./README.md)
- [Telemetry reference package](../../../../docs/references/telemetry/README.md)
- [Observability quickstart](../../../../docs/guides/observability-quickstart.md)
