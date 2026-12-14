# M7 Product Storefront Index parity gate

Status: `local_evidence_passed_serving_admission_pending` for materialized Index serving.

The bounded **Direct** list passed on an isolated instance of the selected
PostgreSQL 16 / C.UTF-8 / standalone gRPC profile. That result does not admit a
materialized Index route or authorize production rollout.

## Current boundary

Mounted Storefront remains owner-native in data ownership: the filtered list now
calls the selected Product catalog read port through Query Graph Direct. Both
native and GraphQL use one host binding, with no reconstruction of a local owner
on an error. No Index traffic switch or Product Index promotion is part of this
state. The retained comparisons are for isolated test runs only; they are not
a second storefront, a live shadow path, or a fallback. Facets stay separate.

The Distribution shadow adapter and comparator are compiled under `cfg(test)`.
The adapter now asks Product for its current structural category subtree and uses the
whole set in the shadow query. An empty subtree produces no matches. Missing owner
capability or a set beyond the Index query budget leaves the owner result intact; the
set is never truncated. The retained PostgreSQL category fixture exercises Product
and Index on descendant, sibling, deleted and unknown categories and reparenting
through a controlled Taxonomy provider. It passed on isolated PostgreSQL 16.13. A shared
owner/Index snapshot and production serving admission are still open.
Matching identities, count and next-page presence alone cannot establish complete
card parity. Track the [category regression and full comparison](implementation-plan.md#preparation-under-the-current-decision)
before admitting a serving shape. Eligibility below refers to comparison.

Current-key Storefront core, EAV, collation and materialized-freshness packets passed on isolated
PostgreSQL 16.13. The same isolated run passed Product/Channel convergence, identity
transitions, linked target availability/recreation/replay checkpoint redelivery, locale
absence and key4 promotion (15 PostgreSQL tests across the retained packets). Replay
checkpoint redelivery uses the attached Index source; this is not broker delivery,
production admission or a full serving-readiness claim.

The standalone Product filtered list and the separate, typed
`ResolveStorefrontCategorySubtree` read share the same category resolver.
Product owns lifecycle and subtree selection; Taxonomy owns parent links.
The Index comparison calls the selected Product provider, never Taxonomy or
the Product database directly. An empty response is an explicit no-match.
A missing provider, malformed or oversized response, failed owner read, or
elapsed deadline cannot remove the filter. This does not mount a new storefront
route or grant serving admission.

When both filters are set, the test-only executor resolves the category
subtree and attribute terms through the two narrow capabilities of the same
selected Product runtime, then intersects their predicates in Index. Both
owner reads and the Index query share one comparison deadline. Neither a
missing capability nor a failed owner call can fall back to an admin port,
drop one predicate, or select an Index page. The two owner operations use
separate read snapshots; this is not evidence of atomicity across Product,
Taxonomy and Index while concurrent writes are in flight.

## Query Graph Direct — isolated execution evidence

The authoritative read in the isolated parity harness now uses the same
Distribution Direct binding as the storefront. The comparison runs afterward
only in tests. On 2026-12-08, an isolated PostgreSQL 16.13 run passed 45 storefront
tests and the separate collation packet under each of `C.UTF-8`, `fi_FI.UTF-8` and
`tr_TR.UTF-8`. The 20-step lifecycle reached archive in each profile.

The Direct-only tests use no materialized source or query port. They verify that
a channel-less deep page preserves its exact request, empty results and typed
owner errors do not trigger a second call, an expired deadline or mismatched
channel dispatches nothing, and an in-flight timeout does not retry. A real
loopback Product gRPC adapter preserves the selected external owner, including
when it rejects a request or is stopped. The server with `mod-commerce` and the
Product storefront with `ssr` pass the scoped `cargo check`. The Commerce
GraphQL resolver test verifies the selected list binding, request preservation
and a typed failure when that binding is missing. All 10 tests in that
Commerce contract test binary passed. These tests do not establish server-side
SQL cancellation for all direct reads.

### Mounted HTTP boundary — passed on an isolated host

The [production-router fixture](../../../../apps/server/tests/product_remote_storefront_http.rs)
uses an ephemeral loopback listener, fresh in-memory SQLite platform state and
an explicit counting Product test double in the external provider slot. With
`mod-commerce,embed-storefront`, the native `POST /api/fn/product/storefront/catalog-list`
and GraphQL `storefrontProductCatalog` made exactly one call to the same selected
Product list port per request (six total). Both transported the same scope, locale,
pagination and search. They agreed on success and empty results; owner
unavailability did not cause a second read and exposed no internal error detail.

The native request intentionally omits the empty optional attribute filter list.
Leptos form encoding omits empty vectors; the server input now defaults that field
to an empty vector instead of rejecting the list before dispatch.

The [real Product packet](../../../../apps/server/tests/product_remote_storefront_http/query_graph_postgres.rs)
also passed with both mounted HTTP routes using the authenticated Product gRPC
adapter, the real `CatalogService`, and a separate disposable PostgreSQL 16.13
database without Index tables. Eight successful HTTP requests produced exactly
eight authenticated Product list RPCs. Both routes agreed on literal percent
matching, locale fallback, draft and channel exclusion, an empty search result,
and an empty second page with the exact total retained. After the gRPC listener
stopped, both returned unavailable rather than an empty or locally served list.
The counting Product fixture also passed again. Both tests use loopback and an
isolated host; they are not browser rendering, a separate-process deployment,
or production qualification.

### Embedded binding, trace and failure regressions

The mounted HTTP fixture in `product_remote_storefront_http.rs` passed both
embedded and loopback gRPC Product bindings. Each exercised the real Leptos
server function and Commerce GraphQL endpoint, checking one Product call per
request, list and page parity, validated trace forwarding, remaining deadlines,
and empty, denied, unavailable and timed-out results. The cases passed in 16.46
seconds after building `rustok-server` with one job and disabling incremental
compilation for that package. This is not a mounted browser/deployment check
and does not establish server-side SQL cancellation for all direct reads.

```bash
cargo --config 'profile.test.package.rustok-server.incremental=false' \
  --config 'profile.test.package.rustok-server.codegen-units=256' \
  test --locked -j 1 -p rustok-server --no-default-features \
  --features mod-commerce,embed-storefront --test product_remote_storefront_http \
  mounted_native_and_graphql_catalog_use_ -- --test-threads=1
```

### Standalone Product and Taxonomy — Direct HTTP evidence

The PostgreSQL 16.16 fixture `postgres_imports_versioned_flex_schemas_across_databases`
passed with Product and Taxonomy in separate processes and separate disposable
databases. Its mounted Commerce host used the `mod-commerce,embed-storefront`
profile and the authenticated gRPC Product provider. Both Direct HTTP entry points
returned the same filtered page, exact total and localized Product tags. After
stopping Taxonomy, both rejected the tagged page; an unrelated search still
returned an empty page without requiring Taxonomy. The same run retained the
legacy HTTP/GraphQL checks, and completed both provider-available and
provider-unavailable branches. See the [host setup](../../../../apps/server/README.md#mounted-product-storefront-evidence)
and [standalone fixture command](../../rustok-taxonomy/docs/README.md#verification).

### Repeatable CI reference profile

Run the manual [M7 Direct PostgreSQL evidence workflow](../../../../.github/workflows/m7-direct-postgres.yml)
from the candidate revision. It provisions its own pinned PostgreSQL 16 image,
requires the libc `C.UTF-8`/UTF-8 database profile, and records the exact source SHA,
toolchain and PostgreSQL settings with its test logs. It builds the mounted
`mod-commerce,embed-storefront` host test and runs two packets:

1. Both mounted HTTP entry points with embedded and loopback gRPC Product, checking
   one selected owner call, preserved deadlines, and no retry on owner failures.
2. Standalone Product and Taxonomy on separate databases, checking list parity
   and category-scoped facets. The facet packet holds actual locks separately
   on Taxonomy ancestry and Product facet values, requires timeout and recovery
   in both cases, then checks that a Taxonomy outage fails only the scoped facet.
   The mounted Leptos and GraphQL routes must also agree on the facet payload
   and reject category-scoped requests on outage while still serving unscoped
   counts. The runner requires facet success markers at both boundaries.

The [runner](../../../../scripts/ci/run-m7-direct-postgres.sh) requires an explicit
loopback disposable database and fails if a required case or success marker is
missing. The standalone harness first compares the complete typed Product list
from embedded and remote providers against the same two-row selection, before
attaching the tag that requires the standalone Taxonomy service. The fixture
has a global Product, a web-only Product, a retail-only Product, an unpublished
Product and a foreign-tenant Product. The two eligible rows share both timestamps
so their order is decided by Product ID.

The in-fixture [baseline probe](../../../../scripts/ci/probe-m7-direct-baseline.py)
asserts that the mounted native and GraphQL first page returns the exact ordered
cards, including fallback text, a real media reference and the expected null
price for this no-Pricing topology. It writes the checked catalog and a separate
facet result to `bounded-first-page.json`. In the same file,
`loopback_http_profiles` contains three independent repetitions for each
combination of caller (native or GraphQL), requested locale (`en` or `de`
with owner fallback to `en`) and client concurrency (one or eight).
Each repetition uses one warmup request per configured client, then 40
measured requests. Every response must match the exact fixture. The report
retains each request duration and response body size, elapsed wall time,
throughput and per-repetition nearest-rank p50/p95. It does not report p99
from 40 samples or average the percentiles across runs.

These samples use the small unpriced fixture and the standalone Product
topology. They characterize the mounted HTTP calls, not owner SQL, gRPC
bytes, embedded Product latency, materialized queries, write costs or
representative deployment capacity. They are one input to M9.1, not
completion evidence for that step.

### Selected Direct profile — isolated run passed

On 2026-12-08, the prebuilt-executable mode reproduced all three fixture cases
on Debian PostgreSQL 16.14 (`16.14-1.pgdg12+1`), UTF-8, libc, with both collation
and character classification set to `C.UTF-8`. PostgreSQL ran in an isolated
filesystem from the exact digest named in the workflow; the Linux amd64
manifest was `sha256:eac82980276bf5dd7ac9bb330e99950da0ef178002ff08279a4a708a5e373b7a`.
The app fixtures ran on loopback with standalone Product and Taxonomy processes
and separate disposable databases.

The unfiltered published first page used channel `web`, requested locale
`de` with Product fallback `en`, and the default published order. Leptos and
GraphQL returned the same two identities in the same order, matching titles,
handles, tags and exact pagination. The measured fixture requests were about
51 ms for Leptos and 69 ms for GraphQL. These are single loopback samples, not a
production latency percentile or load result.

The mounted one-owner checks, real Product statement cancellation and recovery,
and the Taxonomy outage branches passed. Eleven retained Index PostgreSQL cases
also passed on a separate disposable instance of the same PostgreSQL build,
including reference parity, nested admission, and reconciliation/lease hardening.
This qualifies the bounded Direct contract on the selected isolated profile.
The GitHub-hosted workflow has not run on this change set; production SLOs,
rollout authorization, and materialized Index admission remain separate.

### Product owner SQL cancellation

The typed filtered-list port now enforces the request budget inside Product's
PostgreSQL read transaction. It refreshes the transaction-local statement
timeout from the remaining budget before each Product SQL phase and leaves time
to roll back and return a typed, retryable timeout. The SQL budget reserves
one quarter of the request, capped at 100 ms; the separate-process regression
showed that the former 25 ms cap could let gRPC cancel the call before the
owner timeout arrived. This does not lengthen a stricter timeout already set
on the connection. Count, page and card fields
still share one snapshot; Product resolves tag names after commit using the
remaining budget and the originating trace context. No legacy list entry point
or route selection changes.

The existing separate-process PostgreSQL fixture holds a lock on `products`
and observes the list count waiting in PostgreSQL. It requires the embedded
owner and the actual gRPC Product provider to return
`product.storefront_list_sql_deadline`, verifies that the wait ended while the
lock is still held, and checks that the same provider recovers after release.
Both lock probes passed on disposable PostgreSQL 16.16. PostgreSQL logged a
statement timeout for each count, and the same run retained the mounted Leptos
and GraphQL parity checks with Taxonomy running and stopped. Reproduce with
the [standalone fixture command](../../rustok-taxonomy/docs/README.md#verification).

On 2026-12-11, the standalone test passed with separate Product and Taxonomy
processes and two disposable databases on PostgreSQL 16.16 (`C.UTF-8`, UTF8).
It observed and cleared real lock waits in both the Taxonomy hierarchy and
the Product facet-values table before either blocker was released, and the
same filtered counts returned after release. Stopping Taxonomy failed the
category-scoped facet while the category-less facet still returned counts.
The Product list cancellation marker passed in the same run. This targeted
run did not invoke the optional mounted HTTP/browser host, and it does not
admit materialized Index serving or establish a deployment SLO.

The expanded M7 reference runner subsequently passed on December 11 using
base `e9e78511` plus this packet's changes: the SQLite Commerce host booted
with `mod-commerce,embed-storefront`, and Product and Taxonomy ran as separate
processes and databases on PostgreSQL 16.16 (`C.UTF-8`, UTF8). Both mounted
Direct binding tests passed. Leptos and GraphQL returned identical facets,
including one product for the selected subtree and two without the category.
After Taxonomy stopped, both rejected the category request and still served
the two unscoped counts. The runner captured the baseline list response and
all cancellation and outage markers. It did not run a browser or move serving
traffic to Index.

### Mounted Direct list: combined category, search and attribute

The same separate-owner runner checks that both mounted callers return one
localized Product for the root category, title search and `featured=true`.
Changing to `featured=false` yields an empty page in that subtree, but returns
the untagged Product when the category is omitted. Both callers must agree on
the items and page metadata. With Taxonomy stopped, category-scoped requests
must fail rather than return an empty or partial page; the category-less
`featured=false` list must still succeed. This exercises Product Direct over
HTTP, not materialized Index serving or browser rendering.

The reference runner passed all three selected tests on base `f9a00cd9`
plus this fixture change. It used PostgreSQL 16.16 (`C.UTF-8`, UTF8) for the
separate Product and Taxonomy databases, with the mounted host on loopback.
The runner requires both list-filter markers, before and after the outage.

### Browser catalog evidence

The same separate-process fixture passed the Playwright Chromium catalog probe
with `RUSTOK_PRODUCT_TEST_STOREFRONT_PROBE` enabled. Leptos and Next displayed the
matching Product and its link, then submitted a different search and showed the
empty result after the URL updated. The run used Chromium 158.0.8127.0 via
`PLAYWRIGHT_CHROMIUM_EXECUTABLE` against disposable PostgreSQL 16.16. Both HTTP
outage checks also passed after Taxonomy stopped; the browser probe ran only
with Taxonomy available.

This is local catalog-list evidence, not Product-detail or target-deployment
evidence. The browser prefetched a Product detail whose variant-axis table is
absent from the minimal fixture. No detail render, deployment-specific latency
or admission to production serving is claimed.

## Request-shape policy — source complete

- trusted non-empty public channel slug + non-nil UUID is Index-eligible;
- channel-less requests remain typed owner-native on Product key `4`;
- owner-valid offsets through `10_000` are Index-eligible;
- deeper valid pages remain typed owner-native;
- no visibility sentinel, page clamp, cursor rewrite or Product key-5 approximation is used.

## Post-page Product projection — source complete

Raw `projected` remains the generic Index page used for identity/order/count/page evidence.
`public_projected` validates Product title/handle coverage only after raw page completion.
`tag_hydration` is Product-owned, bounded to the selected page identities, and preserves
Taxonomy requested->fallback/canonical-key semantics via the Product-owned tag attachments.

These layers remain separate; post-page errors cannot replace the authoritative owner result or mutate the raw
Index page.

Product title and handle use the requested locale, then the current site default.
The Product shadow uses the generic null policy for missing requested/default values:
`TranslationNotCovered` leaves the page owner-native rather than substituting an
unrelated locale or manufacturing a title or handle. It keeps exactly the same raw
identity, ordering, count and freshness admission.

The retained fixture compares all covered scalar card fields and Product-owned tag
hydration against the authoritative page. It exercises two unrelated locales and
delayed deletion of the site-default locale while an obsolete Index row remains.
The updated Storefront core, EAV, collation and materialized-freshness packets passed
on isolated PostgreSQL 16.13.
On 2026-12-09, after aligning the public locale policy, the Distribution library suite
on isolated PostgreSQL 16.14 (`C.UTF-8`, UTF8) passed with 92 tests and two ignored
by default. The separately selected embedded cancellation fixture and collation
matrix also passed. The Index SQL lock probe returned at 225 ms and did not leave
a backend waiting on the still-held lock. This does not qualify standalone owners
or authorize serving traffic.
The unbudgeted shadow also sends just the selected page IDs to the embedded Product
card-details port. Product checks current tenant, publication and channel visibility
and reads media and prices in one read-only PostgreSQL snapshot. It reuses the mounted
owner's primary-image and Pricing projections, including the requested currency and
channel price precedence. It returns no partial details if a selected Product is no
longer visible. The comparison packet uses real Product media rows and, with
`mod-pricing,mod-region`, the native Pricing adapter with seeded channel, base and
EUR prices. Unsupported transports cannot supply this capability.

This does not establish a shared owner/Index snapshot, facet parity, or latency
admission for card details. The budgeted adapter bounds the card lookup separately.
A live owner translation not yet materialized can
still prevent equivalence; this is not serving admission.

## Separate Product attribute filter resolution

The isolated Distribution comparison resolves category subtrees and attribute
terms through the selected typed Product owner, including over gRPC. Standalone
Product uses Taxonomy for category ancestry. Missing filters do not require an
owner capability; missing or failed capabilities for supplied filters stop the
comparison. Product returns bounded identities or typed expressions, not SQL.
The combined-filter PostgreSQL fixture checks subtree moves, missing categories,
attribute intersection, lock timeouts and recovery.

Category resolution, attribute resolution and the subsequent Index query
share one absolute comparison deadline. Each Product call receives only the
remaining budget, and Distribution rejects an expired call or a response at or
after the deadline. A predicate timeout stops the comparison before later phases
and leaves the authoritative Product result intact. This caller guard does not
replace the owner's SQL cancellation or establish a shared snapshot or serving
admission. Both caller-budget regressions passed in the isolated run below.

### Combined-filter cards and facets

The loopback Product gRPC regression also compares full cards for the
category-and-attribute intersection after reparenting. The fixture checks both
requested and site-default copy, handles, tags and primary image. With native
Pricing enabled, it also checks the USD channel price and compare-at amount.
The separate Product facet call uses the same selected Taxonomy ancestry
provider as the Product list. It ignores the selected boolean's own value,
retains the category subtree, and compares both buckets and the total against
exact Index counts, despite a one-card page limit. The fixture stops the
Taxonomy gRPC provider and checks that a category-filtered facet fails without
an embedded fallback, while a category-less facet still succeeds. The deadline
regression holds separate PostgreSQL locks on the Product category lookup and
facet-value table. It requires a typed timeout, no outstanding database lock wait
while the blocker is still held, an unchanged pooled session timeout, and the
original facet result after release.

On 2026-12-11, the combined-filter regression passed on disposable
PostgreSQL 16.16 (`C.UTF-8`, UTF8), using Rust 1.100.1 and the native Pricing
adapter. The scoped `product_index::storefront_` suite passed all 49 tests
with no skips, including the 20-step lifecycle and the embedded latency
packet. The run used base `485e22a4` plus the localized fixture's shared
media identity fix. This is isolated evidence, not admission to serve.

To rerun the combined-filter regression on a disposable PostgreSQL database:

```sh
: "${RUSTOK_PRODUCT_STOREFRONT_EQUIVALENCE_DATABASE_URL:?set the disposable PostgreSQL URL}"
export RUSTOK_PRODUCT_STOREFRONT_EQUIVALENCE_DATABASE_URL
cargo test --locked -p rustok-distribution --no-default-features \
  --features mod-product,mod-pricing,mod-region --lib \
  -- product_storefront_remote_category_subtree_matches_direct_and_fails_closed --nocapture
```

This loopback fixture does not establish separate-process deployment evidence,
a shared Product/Taxonomy snapshot, or admission to serve from Index.

## Facet evidence and ownership

The mounted facet operation stays on Product. The bounded PostgreSQL test uses a
fixture-owned set of options/values to compare Product's facet totals and buckets
with Index exact counts. It excludes a facet's own selected values while retaining
the other filters. It covers boolean, select, multiselect, localized text, localized
labels, and category subtree counts before and after reparenting, including deleted
and unknown categories. A product with several multiselect values counts once in
the facet's total. Test probes are not an Index facet runtime: they must not be used
as production per-bucket queries, and do not demonstrate top-N for arbitrary dictionaries.

All Product SQL for one facet response now runs in a single read-only,
repeatable-read PostgreSQL snapshot, including the embedded Taxonomy read when it
shares that transaction. A regression revokes a Product's public channel and
renames a facet after the first SQL reads. The earlier response retains the old
label and counts; the following response sees the committed new state. This is a
Product-side guarantee, not cross-owner or Product/Index atomicity.

## Filtered catalog list snapshot

The mounted typed list uses one Product-side read snapshot for category and
attribute selection, exact count, page order and membership, Product translations,
media, tag attachment IDs and native Pricing. Resolve names for the already-read
tag attachment IDs after committing, so an external Taxonomy name lookup does
not hold the Product connection. Embedded category reads use the Product snapshot;
external stores do not share it.

An isolated PostgreSQL regression commits a publish, category move, channel
revocation and translation change after the count statement starts. An in-flight
page and its total keep the earlier state; the next request observes the committed
state. This guarantee is per request, not across pages or between Product and the
Index comparison. The legacy list/read transports are not covered by this change.

## Delayed locale delivery and card parity

The owner-first and budgeted comparison paths retain identity/order/count/next-page
evidence separately from strict card parity. The strict result covers Index-owned
public scalar fields, Product tag hydration and Product media/price enrichment.
An unavailable, incomplete or mismatching phase cannot produce successful card
parity; the authoritative Product page remains the result.

The PostgreSQL fixture changes the requested text, materializes only the configured
fallback, then applies the requested translation. Old-version rows cannot appear
before any delivery. With only the new fallback materialized, IDs and totals can
match but the localized title does not, and strict card parity rejects the
candidate. Requested locale delivery restores parity. A channel revocation also
hides physically stored rows before the refresh arrives. This is not a generic
proof of complete locale materialization or a shared Product/Index snapshot.

## Cross-read consistency evidence on embedded PostgreSQL

The test-only observer builds both Product and Index readers from the same primary
PostgreSQL connection pool, with no remote collaborators. It samples MVCC visibility
before the Product result and after the Index page and card enrichment. If the samples
differ, the observer keeps the owner response and raw diagnostics but excludes the run
from comparable parity evidence. Missing, failed or timed-out samples never qualify.
The observation is deliberately conservative: an unrelated write can invalidate it.

The retained regression holds the real Product count statement on an advisory lock
while a separate transaction commits a channel revocation. Product finishes its
original snapshot with three cards; Index reads the newer state and excludes the
revoked card. This is an inconclusive cross-read sample, not a comparable discrepancy.
Once writes stop, parity can be compared again. A mismatch already present before the
observation starts remains visible as a discrepancy; the witness does not certify
that the Index is fully materialized.
The retained regression and the scoped Storefront suite passed on isolated PostgreSQL
16.13 on 2026-12-07: 40 tests, no skips (including the separate EAV packet).

This is not an imported or shared snapshot. It does not qualify remote or replica
reads, external Pricing or Taxonomy, facets, or deployment budgets. It is not used by
the mounted Storefront or the budgeted adapter.

## Serving-budget policy and timeout enforcement — source complete

`PortContext.deadline_ms` is the original duration budget, not remaining time. The eligibility classifier
therefore requires a host-measured post-owner `remaining_ms`, positive Index, tag, and card-details phase budgets,
safety margin and selected tag and card-details capabilities. Missing/inconsistent/insufficient budget remains owner-native.

`ProductStorefrontIndexBudgetedProjectionExecutor` is a separate **post-owner, non-serving** adapter. It accepts
the already-successful `StorefrontProductList` and only an `Eligible` decision; it does not repeat the owner
read.

For an eligible handoff it:

1. sets projected phase `PortContext.deadline_ms` to the admitted Index budget;
2. applies an outer `tokio::time::timeout` to raw projected Index/EAV execution;
3. validates Product public field coverage only after a successful raw page;
4. sets Product tag phase `PortContext.deadline_ms` to the admitted tag budget;
5. applies an outer `tokio::time::timeout` to Product-owned tag hydration;
6. applies a separate budget and outer timeout to Product card details only after public field validation;
7. keeps timeout/error outcomes separate while preserving the authoritative owner page.

The ordinary `ProductStorefrontIndexShadowExecutor::execute` remains the unbudgeted owner-first evidence path.
It implements the crate-private `ProductStorefrontIndexProjectionPhases` seam consumed by the budgeted adapter.
Mounted Storefront references neither budget policy nor budgeted execution.

## Deterministic timeout evidence — local execution passed

The retained storage-free packet exercises the real budgeted executor through fake implementations of only the
post-owner phase seam. It covers:

- non-eligible decisions starting no projected/tag work;
- projected timeout preserving the authoritative owner result and skipping enrichment;
- projected error skipping public/tag enrichment;
- tag timeout preserving successful raw/public pages and comparison;
- card-details timeout cancelling its future while preserving raw/public pages, tags and the owner page;
- admitted phase `deadline_ms` values reaching both phase boundaries;
- a fast eligible path preserving Product identity/exact-count/page semantics, covered public fields and Product
  tag projection.

Never-completing phases use `std::future::pending`; timeout cancellation is still performed by the production
`tokio::time::timeout` wrapper. The local regression covers phase enforcement. This is not deployment latency or provider cancellation evidence.

## Embedded latency and cancellation profile

On 2026-12-08, a disposable PostgreSQL 16.13 database (`C.UTF-8`, embedded
Product and Index) ran 10 warmups and 100 sequential observations on three
synthetic products, two cards per page. Every measured candidate passed strict
card parity.

| Path | p50 | p95 | p99 |
| --- | ---: | ---: | ---: |
| Product owner read | 1.027 ms | 1.723 ms | 1.909 ms |
| Extra non-serving Index comparison, including enrichment | 4.842 ms | 6.316 ms | 6.856 ms |

Before the fix, with a separate fixture transaction locking `index_entities`,
the 250 ms caller budget returned the Product page after 251 ms without
enrichment. PostgreSQL was still waiting on the lock another 250 ms later.

The budgeted embedded path now sends a monotonic deadline to the localized
Index query adapter. PostgreSQL recomputes the remaining budget before each
readiness lookup, page and exact-count statement, clamps it to the existing caps,
and applies it with transaction-local `statement_timeout`. A small margin
reserves time for rollback before the outer caller timeout. An expired deadline
cannot become a zero (unlimited) PostgreSQL timeout. The ordinary non-budgeted
paths keep their existing limits.

The same isolated regression now receives the typed PostgreSQL page timeout at
225–226 ms while retaining the Product page. The backend no longer waits with the
lock still held, its original pool session timeout is restored, and comparison
recovers after the lock is released. This only qualifies the local Index SQL
path. It does not prove cancellation of owner-side enrichment work,
deployment SLOs, or a speedup.

Rerun the explicit profile on a disposable PostgreSQL database only:

```sh
: "${RUSTOK_PRODUCT_STOREFRONT_EQUIVALENCE_DATABASE_URL:?set the disposable PostgreSQL URL}"
export RUSTOK_PRODUCT_STOREFRONT_EQUIVALENCE_DATABASE_URL
cargo test --locked -p rustok-distribution --no-default-features --features mod-product --lib \
  -- storefront_embedded_latency_and_database_cancellation_profile --include-ignored --nocapture
```

## External Taxonomy gRPC cancellation

The selected Taxonomy term-name service now enforces the remaining request
deadline as a transaction-local PostgreSQL statement timeout, separately before
reading terms and translations. The owner rolls back before returning a typed
timeout. Embedded callers' existing transaction path and transport wire are
unchanged.

On 2026-12-08, the real gRPC provider and handler ran over loopback against
isolated PostgreSQL 16.13. The regression held locks on each owner table,
observed the SQL wait, then required the provider to stop that wait before the
blocker was released. The same pooled connection retained its original timeout.
Product tag hydration against that gRPC provider reported failure without
fabricating empty tags and recovered after release. All seven owner-read tests
passed without skips.

```sh
: "${RUSTOK_TAXONOMY_GRPC_CANCELLATION_DATABASE_URL:?set a fresh disposable PostgreSQL URL}"
export RUSTOK_TAXONOMY_GRPC_CANCELLATION_DATABASE_URL
cargo test --locked -p rustok-taxonomy --features service --test owner_read \
  -- --include-ignored --nocapture --test-threads=1
```

This covers the selected external Taxonomy adapter on an isolated profile only.
The native Pricing collaborator reads on the Product connection; this run does
not bound that SQL or imply a remote Pricing adapter. The external Product
boundary now exposes typed, bounded post-selection tag and card calls. Priced
cards still require a configured Pricing owner adapter; an explicit currency
without that adapter returns unavailable rather than an unpriced success.
The isolated PostgreSQL 16.14 fixture also compared a selected Index page against
Product over gRPC with native Pricing wired into the owner: channel USD (including
compare-at), base EUR, media, and public fields matched; a category filter without
a remote schema resolver was rejected. This is not a standalone Pricing
deployment or serving admission.

## Separate Product and Pricing read profile

The standalone Product catalog and Pricing service can be configured as two
processes on the current migrated PostgreSQL schema. Product selects or checks
the page before making one typed Pricing batch call. Pricing resolves the active
Channel and selected Product SKU identities, performs its own bounded SQL read,
and returns exact decimal prices. Price absence and provider failure are
distinct outcomes. No Product snapshot is held across this RPC, and no
distributed snapshot, remote price writes, traffic change or production
serving admission is implied. See the [Pricing service configuration](../../rustok-pricing/README.md#standalone-storefront-price-reads).

The separate-process regression requires a disposable PostgreSQL admin URL,
builds the two owner binaries and uses a minimal read schema in an isolated
database (not a platform migration rehearsal):

```sh
cargo build --locked -p rustok-product -p rustok-pricing \
  --features rustok-product/service,rustok-pricing/service --bins
export RUSTOK_PRICING_EVIDENCE_PRODUCT_BIN="$PWD/target/debug/rustok-product-catalog-service"
: "${RUSTOK_PRICING_EVIDENCE_DATABASE_URL:?set a disposable PostgreSQL admin URL}"
export RUSTOK_PRICING_EVIDENCE_DATABASE_URL
cargo test --locked -p rustok-pricing --features service,rustok-product/service \
  --test storefront_process -- --ignored --nocapture
```

When `CARGO_TARGET_DIR` is overridden, use its `debug` directory for the binary.

On 2026-12-09 the two binaries passed on PostgreSQL 16.14 (`C.UTF-8`, UTF8).
With one Product database connection the card batch preserved order and an
unpriced Product, matched the Direct catalog price in USD (including compare-at),
and resolved EUR. A real PostgreSQL lock wait ended before lock release, the
request returned a timeout and the next read recovered. Stopping Pricing returned
unavailable instead of dropping prices. This isolated profile did not exercise a
browser, production traffic, or a full migration/rollout.


## Product media and native Pricing SQL deadlines

The bounded post-page card read uses the remaining phase budget in its existing
Product read-only snapshot. It re-arms transaction-local `statement_timeout`
before visibility, media and media translations, variant lookup, and the
native Pricing query on that same connection. A typed timeout rolls back
without returning partial details. Ordinary Storefront catalog listing does
not acquire this new phase budget.

On 2026-12-08 the PostgreSQL 16.13 fixture, with native Pricing enabled, verified
independent lock contention on the four media/price reads. Variant lookup was
probed directly because the earlier Index freshness query also reads variants.
For photos, translations, and actual prices, the budgeted comparison kept the
already completed Product page with its original photo and price. In all four
cases PostgreSQL stopped waiting before the blocker released, the pooled session
restored its previous setting, and comparison recovered. The scoped Storefront
suite passed 42 tests without skips.

```sh
: "${RUSTOK_PRODUCT_STOREFRONT_EQUIVALENCE_DATABASE_URL:?set the disposable PostgreSQL URL}"
export RUSTOK_PRODUCT_STOREFRONT_EQUIVALENCE_DATABASE_URL
cargo test --locked -p rustok-distribution --no-default-features \
  --features mod-product,mod-pricing,mod-region --lib \
  -- product_storefront_card_details_match_pricing_owner_for_channel_and_currency --nocapture
```

This qualifies the embedded Product and native Pricing paths locally, not
an external Pricing transport or deployment admission.

## One-product lifecycle: 20 ordered checkpoints

The retained `storefront_twenty_steps_for_one_product` packet follows one
synthetic Product ID from creation to archive against one isolated database.
It records a checkpoint only after its assertions succeed.

1. Create a draft with two translations, one variant and native USD pricing.
2. Materialize the draft and verify neither public read exposes it.
3. Publish and compare both pages and their counts.
4. Retry publish without another revision, timestamp or Outbox row.
5. Read the requested Finnish title and handle.
6. Read the configured English fallback when Swedish is absent.
7. Rename the Finnish translation and refuse the stale Index row.
8. Apply only the fallback refresh; matching IDs/count must not pass card parity.
9. Apply the requested locale and recover full card parity.
10. Apply the same source mutation again and require a duplicate result.
11. Refuse an edit using an old owner revision, without a new Outbox row.
12. Change the variant SKU and price through Product and native Pricing.
13. Read the primary photo from fixture data.
14. Edit and read its localized alt text through the Product owner.
15. Attach and hydrate a tag through native Taxonomy.
16. Read a literal title search containing percent and underscore through Product only.
17. Revoke channel visibility and require both public reads to hide the product.
18. Explicitly clear the allowed-channel list, reconcile, and recover parity.
19. Unpublish and verify the product is absent from page and total.
20. Archive and verify the final Product and Index results agree.

A bare `{}` metadata patch does not clear the previous channel scope; step 18
sends an explicit empty `allowed_channel_slugs` list. The first complete run
passed all 20 checkpoints on isolated PostgreSQL 16.13. The full Storefront
suite then passed 43 tests per profile, including all 20 lifecycle checkpoints,
on `C.UTF-8`, `fi_FI.UTF-8`, and `tr_TR.UTF-8`, without skips.
This packet uses real Product commands, transactional Outbox persistence, native Pricing and
Taxonomy, and the current Index source/mutation store. It controls refresh
order directly instead of exercising live broker delivery; photo upload,
physical deletion, and mounted deployment admission are not covered.

```sh
: "${RUSTOK_PRODUCT_STOREFRONT_EQUIVALENCE_DATABASE_URL:?set the disposable PostgreSQL URL}"
export RUSTOK_PRODUCT_STOREFRONT_EQUIVALENCE_DATABASE_URL
cargo test --locked -p rustok-distribution --no-default-features \
  --features mod-product,mod-pricing,mod-region --lib \
  -- storefront_twenty_steps_for_one_product --include-ignored --nocapture
```

## Current Product key-4 promotion — isolated PostgreSQL packet passed

Current Product runtime code publishes one 15-field schema on routing key `4` and derives replay delivery IDs
with `derive_index_schema_source_event_id`. Lower Product keys are historical persisted identities, not runtime
compatibility implementations.

The retained PostgreSQL packet now exercises the staged authority transition with production Product/Index
migrations and current distribution composition: ordinary-register lower storage fixture plus real key4,
materialize/query one real key4 Product mutation, call `register_current`, require typed `Inactive` for the
lower key, and rebuild current runtime composition on a separate connection where only Product key4 is
published and the existing key4 materialization remains readable.

The lower key3 contract in this packet is explicitly storage/probe-only: it is derived from the current
immutable Product contract with a lower routing key and does not reconstruct or select the deleted historical
Product key3 implementation. No key3 source/factory or runtime dual-read path is added.

The focused contract/packet is retained in `m7-product-current-schema-promotion.md`,
`verify-index-product-current-schema-promotion.mjs`, and
`verify-index-product-current-schema-promotion-postgres-packet.mjs`. The packet passed locally on isolated PostgreSQL 16.13 without promoting a real tenant.

## Search/collation/EAV source state

Product bounds the input at 1022 bytes and applies case folding and literal substring
escaping. Nonblank title searches are explicitly excluded from Index shadow
comparison: Product's response is retained without Index or enrichment work.
The PostgreSQL storefront packet checks literal percent, underscore, exclamation
mark, backslash, multibyte input, ASCII case folding, and maximum escaped length
on the owner path. Generic Index pattern matching remains unchanged. The PostgreSQL
packet passed on isolated PostgreSQL 16.13; title search must stay on Product until both
semantics and deployment collation are qualified.

The separate collation packet reports PostgreSQL version, encoding, locale provider,
collation and character classification, plus stored and actual collation versions.
A version mismatch fails the packet. Turkish dotted/dotless I makes changes in Product's
case folding visible even when the generic literal `LIKE` checks pass. The packet
does not make title search Index-eligible.

On 2026-12-08 the isolated PostgreSQL 16.13 libc matrix passed on `C.UTF-8`,
`fi_FI.UTF-8` and `tr_TR.UTF-8`: each profile ran 40 Storefront tests plus the
collation packet, without skips. Product's query for `istanbul` found `Istanbul`
in the first two profiles, but not on Turkish; it found `İstanbul` on all three.
The generic Index probe found only the literal lowercase title in all three cases.
This is local profile evidence, not admission of a deployment, ICU collation, or
nonblank title search.

For deployment evidence, point the three variables below at a **disposable database**
provisioned with the same server version, locale provider, collation and character
classification as the selected profile. Do not point these fixtures at the live
application database: they create schemas and run migrations. The collation packet
does not fall back to `DATABASE_URL`. Save the printed locale evidence and both test
summaries, and reject any run with a skipped packet.

```sh
: "${RUSTOK_PRODUCT_STOREFRONT_COLLATION_DATABASE_URL:?set the disposable PostgreSQL URL}"
export RUSTOK_PRODUCT_STOREFRONT_COLLATION_DATABASE_URL
export RUSTOK_PRODUCT_STOREFRONT_EQUIVALENCE_DATABASE_URL="$RUSTOK_PRODUCT_STOREFRONT_COLLATION_DATABASE_URL"
export RUSTOK_PRODUCT_STOREFRONT_EAV_EQUIVALENCE_DATABASE_URL="$RUSTOK_PRODUCT_STOREFRONT_COLLATION_DATABASE_URL"
cargo test --locked -p rustok-distribution --no-default-features --features mod-product \
  --test product_storefront_search_collation_postgres \
  -- --exact generic_like_default_vs_index_c_collation_matrix --nocapture
cargo test --locked -p rustok-distribution --no-default-features --features mod-product --lib \
  -- product_index::storefront_ --nocapture --test-threads=1
```

Product-owned EAV resolution supplies neutral typed term expressions; missing option identities remain
bind-free `Never`. Current Product Index remains one 15-field schema on routing key `4`.

## M9.1 materialized query-port baseline

The build-mode [disposable PostgreSQL runner](../../../../scripts/ci/run-m7-direct-postgres.sh)
records `materialized-read-baseline.json` after the named
[ordinary and localized Index test](../src/infrastructure/postgres/postgres_reference_equivalence_tests/read_baseline.rs)
returns successfully. It seeds 64 roots with tied timestamps, an English row per
root and French titles on every third root. The test checks the first 12 IDs in
tie-break order, the exact count, continuation presence and each returned title
against the deterministic seed before accepting any observation. Ordinary
requests read English; localized requests prefer French and fall back to English.

The packet contains warm observations for 1 and 8 clients, 3 repetitions per
path and concurrency, one warmup per client and 40 measured calls per
repetition. Both paths use the same four-connection pool limit. The artifact
keeps all observations and per-repetition p50/p95 in microseconds, without p99.
These are internal Index query-port timings, not mounted Product HTTP, owner SQL,
a full catalog-card comparison, or a deployment capacity baseline.

## Remaining fail-closed parity/evidence gates

1. Re-run the bounded Index SQL evidence and verify latency/cancellation against the selected runtime profile, including owner collaborators.
2. Review the local key4 evidence before approving any tenant promotion.
3. Review the embedded concurrent-read evidence, then qualify cross-read consistency and enforced phase budgets on the selected runtime profile. Keep facet serving owner-native.
4. Verify literal matching, case folding and collation on each deployment. Exclude mismatched shapes.
5. Stale locale/readiness/admission/restart evidence outside the focused promotion packet remains maintainer-run.
6. Any serving router must preserve channel-less/deep-page owner-native branches and traffic switch remains last.

## Next source boundary

Do not move mounted Storefront traffic from source inspection alone. The focused promotion/restart packet is now
retained in source; further authoritative serving composition depends on deployment admission of the local
key4 and timeout results alongside Storefront parity/collation and stale-readiness evidence. Source fixes should respond
to those runs rather than weakening the gate.

## Source guards

- `verify-index-product-storefront-serving-budget-policy.mjs` locks host-measured budget classification and
  separation from enforcement;
- `verify-index-product-storefront-budgeted-execution.mjs` locks post-owner phase timeout enforcement;
- `verify-index-product-storefront-budgeted-execution-evidence.mjs` locks the deterministic retained timeout
  packet and test-only phase seam;
- `verify-index-product-current-schema-promotion.mjs` locks the single-current key4 promotion contract;
- `verify-index-product-current-schema-promotion-postgres-packet.mjs` locks the staged key4 promotion/restart
  PostgreSQL packet source;
- `verify-index-product-storefront-shadow-executor.mjs` keeps the ordinary evidence executor separate;
- request-shape, public-projection, tag-hydration, collation and key4 guards remain retained;
- `verify-index-product-storefront-parity-gate.mjs` keeps mounted Storefront owner-native.
