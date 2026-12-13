# `rustok-index` Architecture Documentation

## Reading guide

Start with the [implementation plan](./implementation-plan.md). It separates
current serving behavior, proposed comparisons and historical evidence.

| Question | Where to start |
| --- | --- |
| Why keep a materialized engine when owners can answer directly? | [Benefits and trade-offs](./implementation-plan.md#mission) and [strategy selection](./implementation-plan.md#target-architecture) |
| What serves the storefront now? | [M7 Direct checks](./m7-product-storefront-parity-gate.md#current-boundary) |
| What comes next? | [M9 delivery order](./implementation-plan.md#query-graph-delivery) and [one logical plan](./implementation-plan.md#one-logical-plan) |
| Can an independent supplier publish data and query it? | [Current native source contract](../ports/README.md) and [M9.6 acceptance](./implementation-plan.md#public-index-and-query-graph-contracts) |
| What will we compare? | [Shared PostgreSQL joins](./implementation-plan.md#shared-postgresql-joins) and [same-variant example](./implementation-plan.md#one-product-one-matching-variant) |
| How do independently deployed owners participate? | [Independent providers](./implementation-plan.md#independent-providers) and [source contracts](./module-source-integration.md) |
| Which writes can stop safely? | [Product write cost](./implementation-plan.md#product-write-cost) and [materialization lifecycle](./implementation-plan.md#materialization-lifecycle) |
| When can a plan serve traffic? | [Metrics](./implementation-plan.md#acceptance-metrics), [Comparison protocol](./implementation-plan.md#comparison-protocol) and [release conditions](./implementation-plan.md#release-evidence-and-withdrawal) |
| Who maintains ranked results? | [Search ownership and the catalog migration](../../rustok-search/docs/implementation-plan.md#catalog-search-without-retired-index-tables) |

The storage and recovery sections below apply to materialized queries. The
Direct catalog binding needs no copy of the Product catalog in Index.

## Verification

- `cargo test -p rustok-index` for the default suite.
- [Maintainer validation](./operations.md#maintainer-validation) to explicitly run the
  PostgreSQL tests with a disposable database.
- `cargo xtask module validate index`

## Query continuation admission (FS-07 bounded remediation, 2026-10-28)

The same bounded FS-07 continuation makes PostgreSQL drift/repair transaction
rollback failures observable as typed storage errors instead of discarding the
rollback result. This preserves the primary error only after rollback succeeds;
it does not establish runtime failure-injection evidence or full-crate readiness.



The encoded `Pagination::Cursor.after` value is limited to **64 KiB**
(`MAX_QUERY_CURSOR_BYTES`) at query-shape validation, before any Base64 allocation
or checksum work. Both ordinary and localized query cursor codecs reject
oversized encoded inputs and refuse to emit continuations above the same limit.
This is a request-size admission constraint, independent of the separate 8 KiB
JSON source-replay cursor budget. Cursor wire versions and query/fingerprint
semantics are unchanged. Large sortable text values may prevent emitting a
continuation and surface a typed codec error rather than an unusable token;
production consumers should avoid ordering by unbounded text.

For an `IN` filter, validation resolves the named field path once and checks every
operand against that field's scalar type. The shared 1,024-operand limit and
typed validation errors still apply.

Targeted `IndexSourceLoadRequest` now also rejects nil entity ids for
every requested key before any source call; schema-specific locale validation
still belongs to the owner executor. Index CI enforces crate-scoped compilation
and lib unit tests, with successful execution evidence still pending.

This is **source-only, unverified** until scoped Rust checks and owner/runtime
validation execute. It does not establish FS-07 Index crate audit completion.

## Materialized storage and recovery

1. **Schema-Agnostic PostgreSQL JSONB Storage**: Envelopes entity state into benchmarked `JSONB` structures while maintaining independent relational graphs (`index_links`).
2. **Derived Secondary Indexes**: Derives eligible B-tree and GIN definitions from the schema. Physical maintenance requires the guarded operator command.
3. **Derived and Sealed Cursor Boundaries**: Query keyset cursors are checksummed and scope-bound; owner source cursors use a separate authenticated, confidential, tenant/schema/source-bound codec plus a private server `SecretRef` keyring, sealed one-page service boundary, and bounded GraphQL transport. Drift discovery uses a separate exact-scope candidate contract, read-only PostgreSQL `txid` visibility fence, bounded two-phase keyset reader, double-observed owner/materialized confirmation, serializable idempotent finding persistence, authorization-gated lifecycle audit, durable targeted-repair reservations/receipts, concrete missing-entity and orphan-link repair paths through command-bound inbox identities, and an immutable authorization-gated recovery ledger for ambiguous `prepared` commands.
4. **Durable Rebuilds & Persisted Readiness**: Fences stale checkpoint writers with advisory locks, deduplicates mutations via `index_inbox`, logs consistency findings (`index_consistency_findings`), and fail-closes authoritative cutover unless the explicit tenant schema set matches active persisted `index_schemas` contracts exactly.

## Canonical Storage Tables

The module-owned migration source keeps the generic Index storage vocabulary explicit:

- `index_schemas` — versioned owner-published schema contracts;
- `index_entities` — tenant-leading materialized entity envelopes and tombstones;
- `index_links` — independently relational ordered links;
- `index_inbox` — durable delivery deduplication and processing leases;
- `index_jobs` — bounded schema/index/rebuild/reconciliation work;
- `index_checkpoints` — ingestion and rebuild cursors;
- `index_consistency_findings` — durable drift and repair diagnostics.

These seven tables form the original materialized storage foundation. The
[migration chain](../src/migrations/mod.rs) also records job recovery audits,
finding lifecycle events, repair commands, recovery decisions and PostgreSQL
storage identity. Source modules remain authoritative for their own data
and do not write Index storage directly.

## M3 Partition Evidence Status

- M3 partition evidence packet tooling: `complete`
- M3 partition evidence capture/assembly: `complete`
- M3 partition baseline/shadow snapshot runner: `complete`
- M3 partition query evidence runner: `complete`
- M3 partition mutation/WAL evidence runner: `complete`
- M3 partition maintenance evidence runner: `complete`

The repository owner still executes and retains the PostgreSQL packet. Source-complete tooling and documentation do not authorize production partition cutover. The real query, mutation, maintenance, and cutover measurements remain open. Real mutation, maintenance, and cutover evidence remain open; maintenance and cutover evidence remain open; cutover evidence remains open until one complete retained owner-run packet satisfies admission.

- [M3 partition evidence runbook](./partition-evidence-runbook.md)

---

## Related documents

- [Implementation Plan](./implementation-plan.md)
- [Query Graph execution](../../../../DECISIONS/2026-12-03-index-query-graph.md) and [source map, delivery sequence and release criteria](./implementation-plan.md#query-graph-delivery)
- [Index Operations and Recovery](./operations.md)
- [Source Module Integration Contract](./module-source-integration.md)
- [M5 Mutation Event Commit/Ack Contract](./m5-mutation-event-ack-contract.md)
- [M5 Exact Source Refresh Event Worker](./m5-source-refresh-event.md)
- [M5 Product Locale Refresh Owner Ledger](../../rustok-product/docs/index-locale-refresh-ledger.md)
- [M5 Product Refresh Canonical Writer](../../rustok-product/docs/index-refresh-canonical-writer.md)
- [M5 Product Refresh Durable Relay Step](../../rustok-product/docs/index-refresh-relay-step.md)
- [M5 Product Refresh Typed Event Family](../../rustok-product/docs/index-refresh-event-family.md)
- [M5 Social Graph Production Mutation Route](./m5-social-graph-mutation-route.md)
- [M5/M6 Source Replay Contract](./m5-m6-source-replay-contract.md)
- [M6 Explicit Source Absence Watermark](./m6-explicit-source-absence-watermark.md)
- [M6 Confidential Source Continuation Codec](./m6-source-continuation-codec.md)
- [M6 Server-owned Source Continuation Keyring](./m6-source-continuation-server-keyring.md)
- [M6 Bounded Stale-entity and Orphan-link Candidates](./m6-bounded-drift-candidates.md)
- [M6 PostgreSQL Drift Candidate Reader](./m6-postgres-drift-candidate-reader.md)
- [M6 Drift Candidate Confirmation](./m6-drift-candidate-confirmation.md)
- [M6 Confirmed Candidate Finding Persistence](./m6-confirmed-candidate-finding-persistence.md)
- [M6 Drift Finding Lifecycle](./m6-drift-finding-lifecycle.md)
- [M6 Targeted Drift Repair](./m6-targeted-drift-repair.md)
- [M6 Concrete Missing-entity Repair](./m6-missing-entity-repair-composition.md)
- [M6 Concrete Orphan-link Repair](./m6-orphan-link-repair-composition.md)
- [M6 Prepared Repair Recovery](./m6-prepared-repair-recovery.md)
- [M6 Concrete Repair PostgreSQL Harness](./m6-repair-execution-postgres-harness.md)
- [M6 Concrete Repair Retained Evidence Admission](./m6-repair-retained-evidence-admission.md)
- [M6 Product Locale Absence PostgreSQL Harness](./m6-product-locale-absence-postgres-harness.md)
- [M6 GraphQL Exact-entity Diagnosis Transport](../../../../apps/server/docs/index-drift-diagnosis-graphql-transport.md)
- [M6 One-page Missing-entity Diagnosis](../../../../apps/server/docs/index-drift-source-page-diagnosis.md)
- [M6 Sealed Source-page GraphQL Transport](../../../../apps/server/docs/index-drift-source-page-graphql-transport.md)
- [M6 Bounded Source-call Timeout](./m6-source-call-timeout.md)
- [M6 Bounded Replay Dry-run](./m6-bounded-replay-dry-run.md)
- [M6 Targeted Replay Mutation Application](./m6-targeted-replay-mutation-application.md)
- [M6 Cooperative Replay-page Interruption](./m6-cooperative-page-interruption.md)
- [M6 Replay Retry Transition Store](./m6-replay-retry-transition-store.md)
- [M6 Replay Dead-letter Admission](./m6-replay-dead-letter-admission.md)
- [M6 Replay Job Leases](./m6-replay-job-leases.md)
- [M6 Bounded Multi-page Replay Runner](./m6-bounded-multipage-runner.md)
- [M6 Replay Runtime Host Composition](./m6-replay-runtime-composition.md)
- [M6 Reconciliation Retry Transition Store](./m6-reconciliation-retry-transition-store.md)
- [M6 Reconciliation Runner Retry Wiring](./m6-reconciliation-runner-retry-wiring.md)
- [M6 Reconciliation Host Scheduler](./m6-reconciliation-host-scheduler.md)
- [M6 Drift Finding Inspection](./m6-drift-finding-inspection.md)
- [M6 Drift Digest Finding Writer](./m6-drift-finding-writer.md)
- [M6 Bounded Drift Digest Producer](./m6-drift-digest-producer.md)
- [M6 Locale-Optional Drift-Finding Scope](./m6-drift-finding-locale-scope.md)
- [M6 PostgreSQL Drift Snapshot Reader](./m6-postgres-drift-snapshot-reader.md)
- [M6 Reconciliation Dead-letter Admission](./m6-reconciliation-dead-letter-admission.md)
- [M6 Reconciliation Dead-letter Inspection](./m6-reconciliation-dead-letter-inspection.md)
- [M6 Reconciliation Dead-letter Requeue](./m6-reconciliation-dead-letter-requeue.md)
- [M7 Canonical Product Graph Source](./m7-product-graph-source.md)
- [M7 Tenant Schema Readiness Gate](./m7-schema-readiness.md)
- [M7 Product-SalesChannel Relation Admission](./m7-product-sales-channel-relation-admission.md)
- [M7 Product-SalesChannel Owner Ledger](../../rustok-product/docs/index-sales-channel-relation-ledger.md)
- [M7 Product-SalesChannel Freshness Witness](../../rustok-product/docs/index-sales-channel-relation-freshness.md)
- [M7 Product-SalesChannel Cross-owner Resolver](./m7-product-sales-channel-resolver.md)
- [M7 Product Graph Projection Ledger](../../rustok-product/docs/index-graph-projection-ledger.md)
- [M7 Product Attribute Term Contract](./m7-product-attribute-term-contract.md)
- [M7 Product Storefront Index Parity Gate](./m7-product-storefront-parity-gate.md)
- [M7 Product Storefront Localized Query Architecture](./m7-product-storefront-localized-query-architecture.md)
- [M4 Source-owned Schema Registry](./m4-source-schema-registry.md)
- [M4 Single-current Schema Supersession](./m4-single-current-schema-supersession.md)
- [M4 Query Runtime Composition](./m4-query-runtime-composition.md)
- [M4 PostgreSQL Query Port Contract](./m4-postgres-query-port.md)
- [M4 Many-link Aggregate Ordering](./m4-many-link-aggregate-ordering.md)
- [M4 Decimal Aggregate Order Wire](./m4-decimal-aggregate-order-wire.md)
- [M4 Many-link Projection Contract](./m4-many-link-projection.md)
- [M2 Storage Benchmark Contract](./storage-benchmark.md)
- [M2 Replacement Evidence Runbook](./storage-evidence-runbook.md)
- [M3 Retained Partition Capture Runbook](./partition-full-capture.md)
- [M4 many-link `EXISTS` filtering](./m4-many-link-filtering.md)
- [M4 PostgreSQL/reference equivalence fixture, capture, and admission](./m4-postgres-reference-equivalence.md)
- [M4 query planner actualization](./m4-query-planner.md)
- [M4 retained query plan and SQL snapshots](./m4-query-snapshots.md)
- [M4 Social Graph privacy parity shadow](./m4-social-graph-privacy-consumer.md)
- [M5 Product refresh PostgreSQL/Iggy redelivery evidence](./m5-product-refresh-postgres-iggy-redelivery-evidence.md)
- [M6 drift-finding PostgreSQL lifecycle harness](./m6-drift-finding-postgres-harness.md)
- [M6 locale replay checkpoint and one-page worker contract](./m6-locale-replay-checkpoint-worker.md)
- [M6 locale replay command/restart evidence](./m6-locale-replay-command-evidence.md)
- [M6 durable locale replay job scope](./m6-locale-replay-job-scope.md)
- [M6 locale replay runner and GraphQL command scope](./m6-locale-replay-runner-graphql.md)
- [M6 locale-scoped replay source scan foundation](./m6-locale-scoped-source-scan.md)
- [M6 replay graceful interruption and restart](./m6-replay-graceful-shutdown.md)
- [M6 replay mode contract](./m6-replay-mode-contract.md)
- [M6 replay multi-host reclaim evidence](./m6-replay-multihost-reclaim-evidence.md)
- [M6 replay page-duration / lease-heartbeat policy](./m6-replay-page-lease-heartbeat.md)
- [M6 replay pending-future timeout boundary](./m6-replay-pending-future-timeouts.md)
- [M7 linked-target recreate PostgreSQL harness](./m7-linked-target-recreate-postgres-harness.md)
- [M7 linked-target replay/redelivery PostgreSQL harness](./m7-linked-target-replay-redelivery-postgres-harness.md)
- [M7 Product visibility / Channel identity convergence PostgreSQL harness](./m7-product-channel-convergence-postgres-harness.md)
- [M7 Product / Channel identity-transition PostgreSQL harness](./m7-product-channel-identity-transitions-postgres-harness.md)
- [M7 Product current-schema promotion](./m7-product-current-schema-promotion.md)
- [M7 Product materialized/query freshness PostgreSQL harness](./m7-product-materialized-query-freshness-postgres-harness.md)
- [M7 Product materialized/query freshness fence](./m7-product-materialized-query-freshness.md)
- [M7 bounded Product source reconciliation](./m7-product-reconciliation.md)
- [M7 Product-to-SalesChannel automatic convergence](./m7-product-sales-channel-convergence.md)
- [M7 Product Storefront budgeted execution](./m7-product-storefront-budgeted-execution.md)
- [M7 Product Storefront serving-budget policy](./m7-product-storefront-serving-budget-policy.md)
- [M7 Product and ProductVariant tombstone replay](./m7-product-tombstone-source.md)
- [M7 SalesChannel schema, bounded replay source, and retained deletes](./m7-sales-channel-source.md)
- [Index M3 partition cutover rehearsal evidence](./partition-cutover-evidence.md)
- [Index PostgreSQL storage decision](./storage-decision.md)
