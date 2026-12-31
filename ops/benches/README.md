# Benchmarks (`ops/benches`)

This is a standalone workspace crate named `rustok-benchmarks`.

## What is here

- `Cargo.toml` — benchmark crate manifest.
- `benches/*.rs` — Criterion benchmark suites:
  - `tenant_cache.rs`
  - `state_machine.rs`
  - `event_bus.rs`
  - `content_operations.rs`
  - `order_operations.rs`
- `src/index_storage/` — PostgreSQL evidence tooling for `rustok-index`.
- `src/bin/index_storage_benchmark.rs` — selected JSONB read/query evidence runner.
- `src/bin/index_storage_mutation_benchmark.rs` — transactional update/delete WAL
  evidence runner.
- `src/bin/index_storage_maintenance_benchmark.rs` — committed churn and
  pre/post-VACUUM evidence runner.
- `src/bin/index_partition_snapshot_capture.rs` — owner-operated M3 baseline/shadow
  snapshot runner for the canonical Index relations.
- `src/bin/index_partition_query_evidence.rs` — owner-operated M3 baseline/shadow
  query latency, result-parity, plan-normalization, and pruning evidence runner.
- `src/bin/index_partition_mutation_evidence.rs` — owner-operated M3 baseline/shadow
  rollback-only mutation latency and WAL evidence runner.
- `src/bin/index_partition_maintenance_evidence.rs` — owner-operated M3 ordinary
  VACUUM and dead-tuple evidence runner over isolated baseline/partitioned clones.

## Purpose

The Criterion suites detect performance regressions in established platform
paths. The M2 Index storage runners exercise only the JSONB layout selected by the
accepted storage ADR. The rejected typed-EAV and hot-projection implementations
were removed after their exact comparison evidence was archived.

The M2 runners create only schemas prefixed with `idx_bench_`:

- `idx_bench_source`
- `idx_bench_jsonb`

Use a dedicated database because those schemas are dropped and recreated on every
M2 run.

The M3 partition runners are different. The snapshot runner reads the canonical
`index_entities` and `index_links` tables, creates deterministic evidence-ID-bound
shadow parents and children, and copies one repeatable-read snapshot into them. The
query runner compares those canonical and shadow relations read-only. The mutation
runner executes matched updates/deletes through savepoints inside one rollback-only
repeatable-read transaction. The maintenance runner copies both layouts into one
retained evidence-only schema and commits churn only there. None of these runners
renames, drops, or cuts over the canonical relations. The snapshot runner does not rename, drop, or alter the canonical production relations.
Run them only against an owner-approved PostgreSQL 16 evidence database.

## Typical Criterion usage

```bash
cargo bench -p rustok-benchmarks
```

## Index read/query benchmark

```bash
DATABASE_URL=postgres://postgres:postgres@localhost:5432/rustok_index_bench \
INDEX_BENCH_SCALE=smoke \
cargo run -p rustok-benchmarks --bin index-storage-benchmark --release
```

Before timings are accepted, the runner verifies source/JSONB entity and link
cardinality and identical source/JSONB result digests for all shared workloads.

## Index mutation/WAL benchmark

```bash
DATABASE_URL=postgres://postgres:postgres@localhost:5432/rustok_index_bench \
INDEX_BENCH_SCALE=smoke \
cargo run -p rustok-benchmarks --bin index-storage-mutation-benchmark --release
```

The mutation runner validates the selected JSONB affected entity/link counts,
executes every measured update/delete in an isolated transaction, records full JSON
`EXPLAIN (ANALYZE, BUFFERS, WAL)` output, and rolls the transaction back. The
report exposes maximum per-plan-node WAL records, FPI, and bytes without claiming
they are persistent bloat measurements.

## Index maintenance benchmark

```bash
DATABASE_URL=postgres://postgres:postgres@localhost:5432/rustok_index_bench \
INDEX_BENCH_SCALE=smoke \
INDEX_BENCH_CHURN_CYCLES=5 \
cargo run -p rustok-benchmarks --bin index-storage-maintenance-benchmark --release
```

The maintenance runner commits repeated update plus delete/reinsert cycles, checks
exact entity/link cardinality, and records baseline, after-churn, and
after-`VACUUM (ANALYZE)` schema sizes and `pg_stat_user_tables` counters. Ordinary
VACUUM is used deliberately; the benchmark does not hide an unhealthy model behind
`VACUUM FULL`.

## Index partition snapshot capture

Prepare an immutable partition manifest first. Create a reviewed query audit file:

```json
{
  "contract": "index_partition_query_audit_v1",
  "total_templates": 12,
  "tenant_scoped_templates": 12
}
```

Then run:

```bash
DATABASE_URL=postgres://postgres:postgres@localhost:5432/rustok_index_evidence \
INDEX_PARTITION_ALLOW_SHADOW_COPY=1 \
INDEX_PARTITION_MANIFEST=evidence/index-partition/manifest.json \
INDEX_PARTITION_QUERY_AUDIT=evidence/index-partition/query-audit.json \
INDEX_PARTITION_EVIDENCE_ROOT=evidence/index-partition \
cargo run -p rustok-benchmarks --bin index-partition-snapshot-capture --release
```

The explicit copy opt-in is mandatory. The runner requires PostgreSQL 16 with JIT
disabled, verifies that the canonical relations remain ordinary unpartitioned
tables, serializes one evidence ID through an advisory lock, creates only the
deterministic shadow tables, and copies entities and links from one repeatable-read
snapshot. It adds a shadow-only unique source-version index and validated source
foreign key, calculates stable logical SHA-256 digests, captures child relation
sizes, checks orphan links and post-copy catch-up, and publishes `baseline.json` and
`shadow.json` as a no-clobber pair.

The runner intentionally leaves its evidence-ID-bound shadow tables in place for
later query, mutation, maintenance, and cutover-rehearsal measurements. A failed
run may also leave partial shadow state for operator inspection; use a new manifest
and run key rather than silently reusing or overwriting retained evidence.

## Index partition query evidence

Run this only after the matching snapshot runner has completed and left the
manifest-bound shadow relations in place:

```bash
DATABASE_URL=postgres://postgres:postgres@localhost:5432/rustok_index_evidence \
INDEX_PARTITION_ALLOW_QUERY_EVIDENCE=1 \
INDEX_PARTITION_MANIFEST=evidence/index-partition/manifest.json \
INDEX_PARTITION_EVIDENCE_ROOT=evidence/index-partition \
INDEX_PARTITION_QUERY_SAMPLES=7 \
cargo run -p rustok-benchmarks --bin index-partition-query-evidence --release
```

The explicit query opt-in is mandatory. The runner validates the complete prepared
manifest, PostgreSQL 16/JIT settings, canonical-table invariants, shadow comments,
child names, and partition bounds before measurement. It builds exactly
`manifest.repetitions.query` unique tenant-scoped runs from deterministic canonical
entity/link anchors and executes every comparison inside one read-only
repeatable-read transaction.

For every run it verifies baseline/shadow result digest parity, alternates execution
order, calculates nearest-rank p95 latency, retains full JSON
`EXPLAIN (ANALYZE, BUFFERS, WAL)` samples, and produces
`normalized_partition_plan_v1` SHA-256 digests. Every shadow sample must read exactly
one child partition for each used relation. The completed top-level array is
published once as `query.json` with no-clobber semantics.

## Index partition mutation/WAL evidence

Run this only after snapshot capture and while the same manifest-bound shadow
relations remain in place:

```bash
DATABASE_URL=postgres://postgres:postgres@localhost:5432/rustok_index_evidence \
INDEX_PARTITION_ALLOW_MUTATION_EVIDENCE=1 \
INDEX_PARTITION_MANIFEST=evidence/index-partition/manifest.json \
INDEX_PARTITION_EVIDENCE_ROOT=evidence/index-partition \
INDEX_PARTITION_MUTATION_SAMPLES=7 \
cargo run -p rustok-benchmarks --bin index-partition-mutation-evidence --release
```

The explicit mutation opt-in is mandatory. The runner revalidates the prepared
manifest, PostgreSQL 16/JIT/pruning settings, canonical relations, shadow comments,
child names, and partition bounds. It requires canonical/shadow row-count parity and
selects only byte-for-byte matching generic entity/link anchors.

It builds exactly `manifest.repetitions.mutation` unique entity-touch and link-delete
runs. The complete comparison uses one rollback-only repeatable-read transaction.
Every direct validation and every `EXPLAIN (ANALYZE, BUFFERS, WAL, FORMAT JSON)`
mutation is isolated by a savepoint, rolled back, and then the outer transaction is
also rolled back. No measured write is committed.

For every run the runner requires exactly one affected row on both sides, alternates
baseline/shadow order, calculates nearest-rank p95 latency, retains every full JSON
EXPLAIN sample, and records maximum per-sample plan-node WAL bytes conservatively in
`baseline_wal_bytes` and `shadow_wal_bytes`. Each shadow mutation must prune its
target to exactly one child partition. The completed array is published once as
`mutation.json` with temporary-file plus hard-link no-clobber semantics.

## Index partition maintenance evidence

Run this after snapshot capture while the same manifest-bound shadow relations are
still available:

```bash
DATABASE_URL=postgres://postgres:postgres@localhost:5432/rustok_index_evidence \
INDEX_PARTITION_ALLOW_MAINTENANCE_EVIDENCE=1 \
INDEX_PARTITION_MANIFEST=evidence/index-partition/manifest.json \
INDEX_PARTITION_EVIDENCE_ROOT=evidence/index-partition \
INDEX_PARTITION_MAINTENANCE_CYCLES=3 \
INDEX_PARTITION_MAINTENANCE_BATCH=128 \
cargo run -p rustok-benchmarks --bin index-partition-maintenance-evidence --release
```

The explicit maintenance opt-in is mandatory because this runner creates retained
logged tables and commits churn. It first revalidates the prepared manifest,
PostgreSQL 16/JIT/pruning/synchronous-commit settings, ordinary canonical tables,
and the complete evidence-bound shadow catalog. It confirms logical canonical/shadow
parity before creating one deterministic `index_pe_maintenance_<evidence>` schema.

Inside that schema it creates evidence-only baseline and partitioned clones with the
same columns and storage attributes but without production constraints or indexes.
Autovacuum is disabled on every physical clone so the measurement controls when
cleanup occurs. Canonical and retained snapshot-shadow relations are read-only
sources; all updates and delete/reinsert churn are committed only into the clones.

The runner produces exactly `manifest.repetitions.maintenance` unique runs. Each run
applies identical committed churn cycles, checks affected-row and logical digest
parity, flushes `pg_stat_user_tables`, records positive pre-VACUUM dead tuples,
alternates side order, and times ordinary `VACUUM (ANALYZE)` over two baseline heaps
versus every physical partition. It requires zero estimated dead tuples and equal
logical digests after cleanup, retains full per-table statistics, and publishes the
packet-required `baseline_vacuum_ms`, `shadow_vacuum_ms`, `baseline_dead_tuples`, and
`shadow_dead_tuples` in a no-clobber `maintenance.json` array. The evidence schema is
left in place for owner inspection; rerunning the same evidence ID fails closed.

Scale values for the M2 runners:

- `smoke`
- `100k`
- `1m`

Optional M2 environment variables:

- `INDEX_BENCH_LOCALES=en-US,ru-RU`
- `INDEX_BENCH_REPETITIONS=3`
- `INDEX_BENCH_CHURN_CYCLES=5`
- `INDEX_BENCH_OUTPUT=target/index-storage-benchmark/report.json`
- `INDEX_BENCH_MUTATION_OUTPUT=target/index-storage-benchmark/mutation-report.json`
- `INDEX_BENCH_MAINTENANCE_OUTPUT=target/index-storage-benchmark/maintenance-report.json`

All reports remain evidence only. JSONB is already selected by
`DECISIONS/2026-07-24-index-storage-layout.md`; production persistence must
implement that accepted envelope rather than importing benchmark DDL or evidence
shadow relations into runtime migrations.

## Blog HTTP comparison

Use Node 24 on a separate load host. The
[Laravel Rust reference](https://laravel.com/blog/laravel-rust-benchmark)
reports 1,774 successful RPS in a complete error-free ten-second window.
It used k6, MySQL, a 4 GiB app, a 4 GiB database and a separate 2-vCPU
8 GiB generator. This test compares the workload shape. The authenticated
RusToK Blog API includes tenant resolution, RBAC, cursor pagination and
localized projections. The generator, storage, payload and cache paths differ.

Use an isolated release deployment with Blog enabled, Redis active and
normal platform caches retained. Provision 200 visible published posts
by 10 authors in one tenant and locale. Freeze writes during the run.
Use a test deployment with enough API quota for the offered load.
Production security mode forbids disabling rate limits. Never change live
traffic settings for this test.

Set BENCH_URL to the stand's HTTPS origin (HTTP only on loopback).
Inject BENCH_TOKEN with blog_posts:list and blog_posts:read for all
fixture authors. Optionally set TENANT_SLUG and a separate CACHE_TOKEN
with settings:read for cache diagnostics. Otherwise the reader needs that
permission too. Ensure both sessions outlive the run.

```sh
node --test ops/benches/blog-http.test.mjs
node ops/benches/blog-http.mjs smoke
node ops/benches/blog-http.mjs steady > steady.json
node ops/benches/blog-http.mjs ramp > ramp.json
```

Smoke offers 5 RPS for 10 seconds, steady offers 50 for 60 seconds and
ramp increases linearly from 1 to 2,000 over 20 minutes. Each group of
five requests rotates through four list pages and one detail. Preflight
walks all ten pages of 20 and reads one detail, so these are warmed runs.
GraphQL cacheHealth must report healthy Redis before, every 30 seconds
during load and after drain. A failed probe or HTTP 401, 403 or 429
aborts the comparison. Health alone cannot prove cache hits.

JSON windows count completions including body validation. Latencies are
nearest-rank milliseconds for successful requests. Tail completions
after the measurement period are separate. A scheduled arrival over
50 ms late or at the 512 outstanding request cap counts as dropped.
Errors and drops exclude a window from peak and cause nonzero exit.
Check all windows before interpreting peak. Record commit, hardware,
database, payload sizes, CPU, RSS, SQL counts and cache hit/miss deltas
from stand telemetry alongside each report. Repeat runs on the same
hardware before drawing conclusions about relative speed.

The generator also requires a null GraphQL redisError and an aggregate
/health/ready status of ok at every probe. HTTP 200 with degraded status
is rejected even if another dependency caused it. Redis connectivity
alone cannot establish that generation recovery finished. These probes
sample health and do not count toward Blog throughput.

Only a complete 120-window ramp without generator drops and with at
least one qualifying window emits a non-null reference. The signed
difference_percent compares peak successful RPS with the published
Laravel Rust peak. A positive number means more completions per second
in that window. Other windows can still have failures. This comparison
cannot isolate framework overhead or establish sustained capacity.
The test suite checks all 1,200,600 scheduled arrivals mathematically
and uses simulated HTTP responses for the smoke run.

## Storefront catalog with 100 million visible products

Use the same isolated host, credentials and cache checks as above with a
storefront reader and a fixed tenant, locale and channel. Provision a real
catalog with translations, prices, media and variant inventory separately. Freeze writes.
The [Product SQL fixture](../../crates/modules/rustok-product/docs/README.md)
is disposable and cannot populate this HTTP deployment.

```sh
BENCH_WORKLOAD=catalog-100m node ops/benches/blog-http.mjs smoke
BENCH_WORKLOAD=catalog-100m node ops/benches/blog-http.mjs steady > catalog-steady.json
BENCH_WORKLOAD=catalog-100m node ops/benches/blog-http.mjs ramp > catalog-ramp.json
```

Start with smoke. Deep pages and exact totals can be expensive even at
5 RPS. Each five-request group reads pages 1, 2, 1041667 and 2083334
at 48 items per page, then one product from the 160 sampled IDs.
The last page must hold 16 products. This is a repeated hot sample over
a large catalog. It does not simulate uniform random browsing. Preflight
and load reject GraphQL errors, wrong totals and inconsistent page IDs.
Each sampled card must include a title, handle, image URL and nonnegative
decimal price with a three-letter uppercase currency. Details must expose
a translation, image and at least one variant with quantity and stock state.
Zero price and zero stock are valid. The query probes price filter availability
(including a nullable policy result) without applying a price range.
Each window reports successful counts and p50/p95/p99 milliseconds separately
for each page and detail under `operations`. Redis health does not prove cache hits.
A five-second request timeout applies. The blog reference is always null
for this workload. A Laravel Rust comparison needs a matching storefront
implementation, dataset, resource budget, cache policy and request mix.

### Distributed HTTP workloads

Use `BENCH_WORKLOAD=catalog-1m`, `BENCH_WORKLOAD=catalog-500m` or `BENCH_WORKLOAD=catalog-1b` with
the same profiles and credentials. For 500M visible products the last
page is 10416667 with 32 items. For 1B it is 20833334 with 16 items.
These profiles replace the second list slot with a deterministic walk
over interior pages starting at page 2 with stride 7919123. Product
details still rotate through preflight samples. The generator checks
visible totals and card fields, not physical database cardinality,
variant axis completeness or image downloads. Verify those independently.
The overall report includes delayed completions and elapsed time through
drain. Percentiles cover successful requests only. Report errors and
generator drops alongside throughput.

## One million SQLite products with variant axes

Use a fresh file. The generator creates a reduced read schema directly,
bypassing Product writes, migrations and event delivery. The test uses the
public Product service method for a published detail and checks that a second
tenant cannot read the first product. Run the two tests separately.

```sh
mkdir -p target
export RUSTOK_CATALOG_ROWS=1000000
export RUSTOK_CATALOG_FIXTURE="$PWD/target/details-1m.sqlite"
python3 ops/benches/seed_catalog.py "$RUSTOK_CATALOG_FIXTURE" --rows 1000000 --details &&
cargo test --locked -p rustok-product --test catalog_scale_sqlite populated_product_details -- --ignored --exact --nocapture &&
cargo test --locked -p rustok-product --test catalog_scale_sqlite populated_catalog_pages -- --ignored --exact --nocapture
```

On 2026-12-29 the 3,376,250,880-byte fixture contained 4M Product variants,
2M axes, 4M allowed values and 8M assignments. Each of 1,000 distinct
detail calls checked the title, images, variant IDs, SKUs, image assignments,
axes and resolved colour/size pairs. The list run checked 1,000 pages of
48 products and separately fetched synthetic offers. The two runs occupy
independent column groups in [the CSV](catalog-details-1m.csv), paired by
sample ordinal only. Latencies in ms exclude assertions.

| Operation | Median | p95 | p99 | Maximum |
| --- | ---: | ---: | ---: | ---: |
| Published detail | 3.983 | 5.433 | 6.313 | 6.845 |
| Product list | 4.4025 | 5.675 | 6.408 | 7.860 |
| Separate fixture offer SQL | 0.746 | 0.990 | 1.205 | 1.477 |

These are sequential test-profile calls after table counts with uncontrolled
OS caching. The fixture uses image references, synthetic variant stock and
a separate offer table. No Pricing or Inventory provider, image delivery,
HTTP, PostgreSQL or Redis participated. The timings cannot establish
production throughput or performance of a checkout.

## One million populated SQLite cards

Run on a fresh path from the repository root. Select this test explicitly.
The minimal tests use empty temporary tables that shadow populated cards.

```sh
export RUSTOK_CATALOG_ROWS=1000000
export RUSTOK_CATALOG_FIXTURE="$PWD/target/cards-1m.sqlite"
mkdir -p target
python3 ops/benches/seed_catalog.py "$RUSTOK_CATALOG_FIXTURE" --rows 1000000 --cards &&
cargo test --locked -p rustok-product --test catalog_scale_sqlite populated_catalog_pages -- --ignored --exact --nocapture
```

On 2026-12-29 a local test-profile run on SQLite 3.54.1 checked 1,000
distinct pages in one process, using one connection. Direct counts confirmed
1M products, 1M English translations, 2M image references, 1M primary alt
texts and 4M synthetic offers. The file was 911,753,216 bytes. Each page
checked 48 product identities, titles, handles, primary media IDs and alt
texts. A separate SQL read checked 192 SKU identities, two colours, two sizes,
integer prices and stock quantities. The offers are fixture rows. The native
variant, axis, Pricing, Inventory and media delivery paths were not exercised.
There was no HTTP traffic, Redis or concurrent load. OS caches were uncontrolled.

[Raw samples](catalog-1m-samples.csv) use milliseconds in execution order.
Service median / nearest-rank p95 / p99 were 4.503 / 6.283 / 7.263.
Separate offer SQL values were 0.7335 / 1.104 / 1.289. The process took
5.73 s including validation with peak RSS 15,704 KiB (excluding OS cache).

## In-process SQLite catalog check

This separate check calls Product's
`CatalogService::list_published_products_with_locale_fallback`. It can
run without a network listener. Use Python 3 with SQLite 3.41 or newer
for fixture creation (the SQL uses `unhex`). Reserve space for the
fixture, Rust build and operating system on an isolated test volume.
The generator refuses to overwrite a file and stops below 5 GiB free.
A failed load may leave a partial file. Use a fresh path for another run.

From the repository root, first use 100 or 1000 rows to validate the build and
database driver. Repeat with 1000000 for a multi-day check or 100000000 or 500000000 for scale, using a fresh filename each time.

```sh
export RUSTOK_CATALOG_ROWS=1000
mkdir -p target
export RUSTOK_CATALOG_FIXTURE="$PWD/target/catalog-$RUSTOK_CATALOG_ROWS.sqlite"
python3 ops/benches/seed_catalog.py "$RUSTOK_CATALOG_FIXTURE" --rows "$RUSTOK_CATALOG_ROWS" &&
cargo test --locked -p rustok-product --test catalog_scale_sqlite published_catalog_pages -- --ignored --exact --nocapture
```

For the 1M fixture, repeat with a separate filename and append
`--cross-midnight` to the generator command. This aligns page 10417 with
a UTC boundary (33 newer and 15 older records). On 2026-12-29, 20 alternating
runs per build checked all returned IDs in the Rust service. Median times
for that page fell from 106.38 to 3.89 ms (p95 from 139.84 to 4.80 ms).
With default alignment the same page stayed within one day and median time
went from 34.98 to 35.87 ms (p95 from 43.12 to 40.72 ms). These are local
SQLite test builds on a shared host. They do not measure PostgreSQL or HTTP.

Use the ignored `distributed_catalog_pages` test for up to 1000 distinct
pages across equal-width strata. This fixture has no variants, SKU data,
axes, inventory or image files. Counts refer only to physical product rows.
Loading directly with SQL bypasses platform writes and events.

The Python generator inserts batches of up to 100,000 physical rows for a
single tenant, with ascending 16-byte IDs, distinct Unix timestamps,
active status and global channel visibility. A compact WITHOUT ROWID
table and a fixture-specific index on publication time, creation time and
ID support deterministic ordering. This is a reduced read fixture, not a
migration of the production schema. The Rust test opens it read-only on
one connection. It creates empty temporary translation, image and tag
tables from the Product entities. Pricing is unbound. Responses therefore
use the untranslated title fallback. The event bus is the test implementation.

Regenerate older day-only fixtures before running this build.
After loading, the generator groups actual unrestricted rows by UTC hour, rolls them up by day and stores both granularities in
`product_publication_days` in a separate transaction, checks the total and
freezes the fixture against inserts, updates and deletes. It reports this
cost separately. The offline builder is valid only for this synthetic
dataset. PostgreSQL maintains the [same logical summary](../../crates/modules/rustok-product/docs/README.md#storefront-publication-days)
on writes. To reproduce the older full-count baseline on SQLite use the
previous generator without the publication-day table.

Each measurement includes the service's exact total, page query
and result assembly. It verifies the total, page size, every returned ID
in display order and the next-page flag. The five observations cover the
first page, middle, last, one beyond the end and first page again.
They are sequential calls without an HTTP server, Redis or an application
response cache. SQLite and OS caches are not cleared. No throughput,
percentile, production readiness or framework comparison follows from
this check. Remove only the generated fixture after retaining the log.

To check a different operation on the same fixture, keep the same two
environment variables and run the following command after the page test.

```sh
cargo test --locked -p rustok-product --test catalog_scale_sqlite known_product_cards -- --ignored --exact --nocapture
```

This calls `ProductCatalogReadPort::load_storefront_product_card_details`
1,000 times sequentially. Each call supplies 48 known IDs spread across
the catalog, channel web, a system actor and a five-second port deadline.
The check verifies visibility, ID order and absent image and price details.
The 100M fixture visits 48,000 distinct IDs. The initial row-count check
is outside the timing loop. Durations cover the port call only. The
reported percentiles use nearest rank and whole microseconds. This does
not load full product detail pages or measure random concurrent traffic.
