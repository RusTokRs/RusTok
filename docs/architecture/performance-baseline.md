---
id: doc://docs/architecture/performance-baseline.md
kind: project_overview
language: markdown
last_verified_snapshot: snap_jsonl_00000021
source_language: markdown
status: verified
---
# Performance Baseline

This document captures the repeatable evidence workflow for performance changes in
RusToK.

## Purpose

Before a query rewrite, new index, read-model change or partitioning,
a repeatable baseline must be collected to compare the effect of changes.

A basic performance baseline does not replace optimization, but provides an evidence bundle for
architectural decisions.

## What to Collect

The minimum baseline includes:

- top SQL statements from `pg_stat_statements`
- `EXPLAIN` for hot paths
- tenant-scoped snapshot that can be compared over time

## Where the Implementation Lives

Current task implementation:

- [db_baseline.rs](../../crates/utils/rustok-cli-platform/src/db_baseline.rs)

For the search hot path, a live PostgreSQL gate is additionally used:
`crates/modules/rustok-search/tests/postgres_query_plan.rs`. It creates 100,000
temporary tenant-scoped documents, captures `EXPLAIN (ANALYZE, BUFFERS)` and
checks GIN FTS/trigram indexes. Baseline from 2026-06-27: FTS `6.627 ms`,
typo fallback `327.516 ms` on local PostgreSQL 16.

The Product storefront hot path uses
`crates/modules/rustok-product/tests/postgres_migrations.rs`. Its ignored
`storefront_queries_use_indexes_at_representative_scales` test creates an
isolated owner schema, incrementally seeds ten tenants to 10,000, 100,000, and
1,000,000 products, and captures page/count JSON plans. The 2026-07-25 local
baseline recorded page/count execution times of `1.073/0.378 ms`,
`9.922/3.590 ms`, and `0.133/74.400 ms`; the storefront page plan used
`idx_products_storefront_published` at every scale.

## Product catalog on SQLite

On 2026-12-28, the in-process RusToK Product service returned the expected
page contents and exact total for a single tenant with **100,000,000
synthetic active product rows**. The [fixture and commands](../../ops/benches/README.md#in-process-sqlite-catalog-check)
and [assertions](../../crates/modules/rustok-product/tests/catalog_scale_sqlite.rs)
define the scope. The two runs used the same read-only 11,426,643,968-byte
SQLite file. The generator inserted the rows in 368.36 s before statistics
maintenance. This was direct fixture loading, outside the product write API.

### Single-prefix lookup on 2026-12-29

Fifty pairs of Product test processes alternated which build ran first
on the same immutable SQLite file with 100M products. Both builds used
hourly refinement. All 500 calls validated totals, ordering, IDs and
continuation. Each process read five pages in the sequence below.
Times are milliseconds with nearest-rank p95 (48th of 50 observations).

| Request | Prior p50 | Revised p50 | Prior p95 | Revised p95 |
| --- | ---: | ---: | ---: | ---: |
| First | 7.102 | 4.305 | 17.294 | 9.510 |
| Page 1,041,667 | 9.569 | 8.118 | 17.975 | 17.818 |
| Last | 6.183 | 4.725 | 12.901 | 10.999 |
| Beyond end | 4.030 | 2.662 | 7.033 | 5.356 |
| First again | 6.401 | 3.173 | 11.923 | 6.895 |

Compare only within this run. OS caches were uncontrolled. The midpoint
p95 barely moved. The test covers unfiltered, globally visible products
without populated enrichments, HTTP, PostgreSQL, Redis or concurrent load.

### Hourly refinement on 2026-12-29

Twenty alternating pairs of test processes used copies of one 100M-row
fixture, with the prior daily summary restored in the earlier copy.
The first build in each pair alternated. All 200 page checks passed.
The new load took 407.45 s plus 88.63 s to build the two summaries.
Both the 1,158 daily counters and 27,779 hourly counters summed to 100M.
Times below are in milliseconds, with nearest-rank p95.

| Request | Daily p50 | Hourly refinement p50 | Daily p95 | Hourly refinement p95 |
| --- | ---: | ---: | ---: | ---: |
| First | 10.473 | 10.979 | 12.211 | 15.172 |
| Page 1,041,667 | 49.299 | 12.390 | 60.869 | 17.809 |
| Last | 8.615 | 8.539 | 11.229 | 11.877 |
| Beyond end | 5.615 | 4.948 | 7.229 | 8.295 |
| First again | 8.821 | 8.316 | 11.365 | 10.738 |

The midpoint improved while first-page p95 increased. Compare within
this run only. The host was shared and a separate known-ID test ran
during the experiment (1,000 batches of 48, p50 13.792 ms, p95 17.205 ms).
These are in-process SQLite calls without HTTP, Redis or populated
enrichment tables. PostgreSQL write overhead remains unmeasured.

### Paired publication-day checks on 2026-12-29

Twenty alternating pairs of Product test processes read the same 100M-row
SQLite fixture (default alignment, 1,158 UTC days). The earlier build ran
first in each pair. All 200 calls checked IDs, ordering, total and continuation.
The load took 363.82 s before statistics maintenance and the offline summary
took 99.16 s. Neither is included below. Times in milliseconds are from
the Rust service running locally alongside other builds.

| Request | Earlier p50 | Revised p50 | Earlier p95 | Revised p95 |
| --- | ---: | ---: | ---: | ---: |
| First | 7.043 | 6.804 | 9.172 | 8.662 |
| Page 1,041,667 | 34.543 | 31.994 | 39.545 | 34.734 |
| Last | 5.329 | 5.523 | 7.230 | 6.286 |
| Beyond end | 3.468 | 3.604 | 4.249 | 4.817 |
| First again | 5.882 | 6.038 | 7.138 | 7.150 |

The middle page stays within one UTC day. The revision avoids redundant
SQLite membership checks for unrestricted metadata. The separate
[1M boundary case](../../ops/benches/README.md#in-process-sqlite-catalog-check)
exercises the two seeks at midnight. Results vary with host load and page
alignment. Neither experiment measures HTTP, Redis or live PostgreSQL.

### Publication-day seek results

On 2026-12-28 the same five page checks passed in 20 separate test
processes using one regenerated SQLite file (11,426,709,504 bytes).
The offline summary covered 100,000,000 actual rows across 1,158 UTC days.
Loading took 330.16 s before statistics maintenance. Building the summary
took another 96.09 s. Both costs are excluded from read times.

| Request | Median ms | Nearest-rank p95 ms |
| --- | ---: | ---: |
| First | 3.711 | 5.391 |
| Page 1,041,667 | 21.249 | 26.191 |
| Last | 3.081 | 4.152 |
| Beyond end | 2.079 | 2.541 |
| First again | 3.082 | 4.964 |

Repeat the published_catalog_pages test 20 times with the same fixture.
All 100 calls validated total, IDs, ordering and continuation. Only the
unfiltered publication order was measured. OS caching was uncontrolled.
The reduced fixture has uniform publication times and no populated
enrichments. No production PostgreSQL trigger, HTTP, Redis or concurrent
traffic measurements are implied. The following older results and hashes
describe the implementation before publication-day summaries.

### Sequential page calls

Each row below is a single elapsed time in milliseconds for a call to
`CatalogService::list_published_products_with_locale_fallback`. Both
runs checked the same IDs in the same order, total, page size and next flag.
The original query always read from the start of the requested order.
The revised query uses the exact count in the same snapshot to skip an
empty page or read from the nearer end.

| Page | Returned items | Original ms | Revised ms |
| ---: | ---: | ---: | ---: |
| 1 | 48 | 76196.599 | 64104.525 |
| 1041667 | 48 | 203272.471 | 212948.427 |
| 2083334 | 16 | 379045.438 | 57429.384 |
| 2083335 | 0 | 361846.900 | 53017.997 |
| 1 (repeat) | 48 | 54570.982 | 58965.794 |

The last page and one beyond it took about 6.6 and 6.8 times less time,
respectively. The midpoint was slower on the second run. Exact counting
and deep traversal remain expensive. All five revised durations exceeded
the two-second budget in the [Commerce GraphQL resolver](../../crates/modules/rustok-commerce/src/graphql/product_catalog.rs).
The in-process calls had no HTTP deadline.

### Known-ID card calls

Each series made 1,000 sequential calls to
`ProductCatalogReadPort::load_storefront_product_card_details` with 48
known IDs per call. Each checked 48,000 distinct visible IDs, in order.
This operation does not use the modified pagination path. Times are
per batch in milliseconds. The difference between runs illustrates
variability on a shared host.

| Series | p50 | p95 | p99 | Maximum |
| --- | ---: | ---: | ---: | ---: |
| First | 8.549 | 14.451 | 16.873 | 71.297 |
| Repeat | 8.976 | 19.131 | 20.916 | 48.028 |

### Measurement limits

- Local working tree based on `191bc00f042e6261378995142cea6f6a6d6baabd`.
  Rust 1.100.1, Cargo test profile, SQLite 3.54.1 reader and 3.53.4
  generator, Linux x86-64, Core i7-8750H, about 15 GiB RAM. The host was
  shared, including local build activity. OS caches were uncontrolled.
- The [query source](../../crates/modules/rustok-product/src/services/catalog/queries.rs)
  had SHA-256 `7e0cf7e72a4039306a4bcc9278723049fc8345c62d57417b60c62704bbe067d4`
  before and `63bef2e79809f135aa0b417fe826bb52f97e7264f65b9c6964a3f7a85da084f1`
  after the change.
- Reduced SQLite schema with an ordering index specific to this fixture.
  Translations, media and tags were empty. No pricing provider was bound.
  The card calls checked visibility and absent enrichments. No Redis,
  HTTP, PostgreSQL, writes through the platform, search, checkout,
  concurrent traffic or Laravel Rust comparison was tested.

## When to Use

This workflow is needed if any of the following changes:

- a heavy query path
- an index strategy
- a read-side projection
- a caching decision
- storage layout affecting latency

## Recommended Sequence

1. Warm up the target path with representative traffic.
2. Run the baseline task for the desired tenant.
3. Save a JSON artifact for the current date.
4. Apply the query/index/read-model change.
5. Repeat the baseline and compare plans and top statements.

## Limitations

- evidence is only useful if `pg_stat_statements` is enabled on PostgreSQL
- the baseline task itself does not make architectural decisions
- a read-only evidence workflow must not change domain state

## What Not To Do

- do not optimize a query path without a baseline if it affects a common hot path
- do not compare incompatible tenant snapshots
- do not consider a read-model rewrite successful without a repeated baseline

## Related Documents

- [Platform Data Schema](./database.md)
- [Domain Event Flow Contract](./event-flow-contract.md)
- [Platform Architecture Overview](./overview.md)
