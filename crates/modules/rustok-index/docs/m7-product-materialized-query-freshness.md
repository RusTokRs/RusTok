# M7 Product materialized/query freshness fence

Status: `isolated_postgres_equivalence_passed_serving_admission_pending`.

## Query freshness boundary

Product source admission and automatic Product-to-SalesChannel convergence protect source reads, but an
already-produced Index mutation can still arrive after owner state changes. A post-result check is too
late because stale root or linked rows may already have affected filtering, ordering, cursor pagination,
nested projection, aggregate ordering, and exact count.

`rustok-index` therefore owns two module-neutral query admission layers:

1. `PostgresQueryEntityAdmission` fences every compiler-owned materialized `index_entities` relation
   against owner freshness;
2. schema-scoped linked-target availability requires a current materialized+owner-admitted target when
   a validated query actually traverses a link owned by a schema that selected the policy.

Neither layer adds a Product schema, Product relation copy, or new freshness clock.

## Entity freshness admission

Current compiler aliases covered by `PostgresQueryEntityAdmission` are:

- `tN` for root and ordinary joins;
- `mpN_tN` for many projections;
- `mx_tN` for many-filter `EXISTS` paths;
- `mo_tN` for many aggregate-order paths.

The admission changes no user binds, selected columns, plan fingerprint, or cursor contract. Unknown
compiler alias families and missing canonical `is_deleted = FALSE` anchors fail closed.
An alias reused by independent subqueries needs as many anchors as relation
declarations; one valid subquery cannot mask a missing anchor in another.
Index stages owner admission and link availability together for page and exact-count SQL.
It locates insertion points in compiler SQL before adding either predicate,
so an owner subquery can use a local alias without being rewritten again.
If either statement has an unexpected alias or anchor, the layer leaves both
statements unchanged. Successful rewrites do not change bind values.
The PostgreSQL query port applies the combined owner rules to linked entities
even when the query root has no rule or runtime descriptor. Without the separate
link-target availability policy, a stale target is hidden from the projection
and cannot satisfy a filter, but does not by itself exclude the root.

The catalog validates the combined owner predicate before publishing a new
rule. If the combined SQL exceeds its size limit, neither the new rule nor
any change to the existing query and linked-target predicates is retained.
The owner can register a smaller rule for the same schema without rebuilding
the catalog.

Current Product graph owner rules are:

- Product: current projection/revision/relation freshness/Channel generation/visibility request/locale;
- ProductVariant: live same tenant/UUID with `product_variants.index_revision == source_version`;
- SalesChannel: live same tenant/UUID with `channels.index_revision == source_version`.

## Query-path-scoped linked-target availability

Product registers exactly one generic link-target availability policy for its current Product
`SchemaRef`.

The Index runtime derives the single-hop link names actually referenced by the validated `IndexQuery`
across selected fields, filters, and ordering. When no Product link path is referenced, no availability
predicate is added, so scalar-only Product queries do not become dependent on unrelated Variant or
SalesChannel materialization.

When one or more Product links are referenced, the query port injects the same root predicate into page
SQL and exact-count SQL as part of the same rewrite as entity admission:

- inspect only `index_links` rows whose source identity **and source_version** match the current
  materialized Product row;
- inspect only link names referenced by this query;
- require every such current link row to have a matching live `index_entities` target;
- require that target to pass the same owner freshness dispatcher used by ordinary materialized target
  aliases;
- if any current queried link lacks a live owner-admitted target, exclude the Product root.

The predicate is owned entirely by generic Index storage/runtime. Product owner admission still does
not read `index_links` or `index_entities`, and the generic compiler contains no Product/Variant/Channel
branch.

This establishes the semantic distinction required for Product graph authority:

- no current link row for the queried link = authoritative absent relation;
- current link row + current admitted target = authoritative linked relation;
- current link row + missing/stale/deleted target = query fails closed for that Product root, **not**
  authoritative null/empty linked data.

The policy is intentionally query-path scoped and one-hop. Current Product targets are ProductVariant
and SalesChannel, both link-free in the canonical graph, so recursive availability SQL is unnecessary.
If a governed query selects, filters, or sorts through more than one link, the Index rejects it
during query preparation, before issuing either page or count SQL. A fresh first target does not
prove that its descendants are available. Schemas without this policy keep their existing nested
query support.

Ordinary cursor fingerprints bind the distinct root link names referenced by
projection, filters, and ordering. Adding or removing a link can change which
roots are admitted, so reusing such a cursor fails with a query fingerprint
mismatch rather than silently skipping rows. Changing the projected fields
without changing the link set remains allowed. The ordinary wire envelope stays
at version 2, but cursors issued before this fingerprint change must restart at
page one. Localized fold cursors are unchanged.

## Recreate monotonicity remains source complete

ProductVariant and SalesChannel do not need another recreate clock.

Product migration `m20260731_000004_add_product_index_tombstones` and Channel migration
`m20260731_000011_add_channel_index_tombstones` already retain delete source versions at
`OLD.index_revision + 1`, seed same-UUID recreations above the retained tombstone, reject exhaustion,
and clear tombstones only after strict live supersession.

Therefore an old materialized ProductVariant/SalesChannel source version cannot collide with the
recreated incarnation's current owner revision.

## Recreate availability packet

`product_linked_target_recreate_postgres.rs` checks the following behavior with the
canonical availability semantics.

For ProductVariant recreate, the old target row remains physically materialized while Product is
refreshed to its current projection. A scalar-only Product query remains visible, but a graph query that
requests `variants` fails closed with zero rows/exact count until only the current ProductVariant
mutation is applied; then the recreated SKU appears.

For SalesChannel recreate, same UUID/canonical slug is restored before relation convergence. After
freshness-only convergence Product `relation_epoch`, `projection_epoch`, and materialized Product source
version remain unchanged. Scalar-only Product query becomes visible again, but a graph query requesting
`sales_channels` stays fail closed while the old physical Channel target is stale. Applying only the
current SalesChannel mutation restores the recreated Channel name.

## Filter/order/count/runtime equivalence packet

`product_linked_target_availability_equivalence_postgres.rs` uses the shared PostgreSQL query runtime.
It uses two Product roots so one stale linked target can be isolated without hiding unrelated current
results.

For ProductVariant target lag:

- Variant A SKU-only update increments ProductVariant `index_revision` without changing Product
  membership or Product projection;
- the old Variant row stays physically materialized;
- linked `IN` filtering that would otherwise match the stale old SKU returns only Product B;
- `MIN(variants.sku)` ordering returns only Product B;
- exact count is 1 on both query paths;
- a newly composed query runtime on a fresh PostgreSQL session observes the same boundary;
- applying only the current Variant mutation restores Product A and exact count 2.

For SalesChannel target lag:

- Channel A name-only update increments SalesChannel `index_revision`;
- Channel identity generation is explicitly required to remain unchanged, so Product relation/projection
  freshness remains current;
- linked stale-name filtering and `MIN(sales_channels.name)` ordering return only Product B with exact
  count 1;
- applying only the current SalesChannel mutation restores both Products and exact count 2.

A combined Variant SKU and SalesChannel name query uses a fresh read runtime
with no replay source registry. It selects both linked fields, filters and
paginates through the same PostgreSQL read port. Lag in either target alone
excludes Product A; after both refreshes the two Products, exact total, and
new linked values agree with the original runtime. This proves the isolated
materialized read needs no per-source filter calls, not that the production
owners may be moved to separate databases or that Storefront serving is admitted.

The linked filters also run with a one-item cursor page ordered by root Product
title. While a linked target is stale, the unaffected Product is the only row,
the exact total is one, and there is no continuation. A root-only query still
sees both Products. After applying only the current target mutation, both
Products appear on consecutive pages, each reporting the exact total of two.
The Variant case runs the linked cursor check through a freshly composed
query runtime. A second check keeps both linked filters and projections and
orders by descending `MAX(sales_channels.name)` on one-item offset pages in
that query-only runtime. Lag in either target leaves one Product and no next
page. With both targets current, this order reverses the root title and ID
order. The exact total stays the same on every page, including the empty
page past the end. Aggregate ordering still uses bounded offsets, not cursors.

The same query-only runtime also filters one SKU by each of two current
channels while Product changes its owner visibility allowlist. The old
channel stops matching immediately. Neither channel returns the Product
between the owner write and a current Product projection, even after the
durable convergence worker has run. Applying just the new Product projection
restores the same SKU under the new channel with exact total one. The Variant
revision stays unchanged. This exercises Product-owned channel membership
together with a Variant filter, not an independent Variant-to-Channel relation.

The earlier cursor fixture passed on disposable PostgreSQL 16.16 (`C.UTF-8`, UTF8):
one test, no database skip, on base `2a283acb` plus the cursor assertions and an
offline refresh of the existing workspace lockfile. This did not exercise
mounted Storefront traffic or admit production serving.

Together the recreate and equivalence packets cover nested projection, linked filtering, many aggregate
ordering, exact-count parity, target-only update lag, same-UUID recreate lag, and fresh query-runtime
recomposition without introducing process-local availability state.

## Replay/redelivery composition packet

`product_linked_target_replay_redelivery_postgres.rs` composes
canonical ProductVariant replay with real PostgreSQL mutation storage and Product graph queries.

The packet keeps Product membership/projection unchanged while Variant owner state advances from
materialized v1 through an undelivered canonical v2 to current v3. Before v3 materialization, scalar
Product remains visible while the `variants` graph query fails closed.

A fail-once checkpoint adapter injects a crash boundary after the real PostgreSQL v3 mutation commit but
before replay checkpoint durability. The original query runtime and a newly composed query runtime both
immediately expose v3. A newly constructed replay worker then replays the same stable v3 event, receives
`Duplicate`, and commits the checkpoint. The previously unseen v2 event arrives later and receives
`StaleIgnored`; a final v3 redelivery remains `Duplicate`. Neither late delivery can regress target source
version, payload, or graph authority.

The fail-once adapter is only a deterministic test boundary. Generic PostgreSQL replay-job/checkpoint
lease persistence remains owned by the existing M6 replay contract; no Product-specific checkpoint
state is introduced.

## Retained M7 PostgreSQL packets

Six packets passed the [isolated PostgreSQL 16.14 run](m7-product-sales-channel-convergence.md#isolated-postgresql-1614-execution):

1. `product_materialized_query_freshness_postgres.rs`;
2. `product_channel_convergence_postgres.rs`;
3. `product_channel_identity_transitions_postgres.rs`;
4. `product_linked_target_recreate_postgres.rs`;
5. `product_linked_target_availability_equivalence_postgres.rs`;
6. `product_linked_target_replay_redelivery_postgres.rs`.

The isolated packets are not production serving admission.

## Remaining M7 evidence

The linked-target query freshness, availability, equivalence, and replay/redelivery composition source
contracts are now complete. Remaining work before Storefront cutover is no longer another query/replay
policy or owner clock:

- review the retained PostgreSQL packets against the selected deployment profile before admission;
- review the [isolated M7 Events evidence](https://github.com/RusTokRs/RusTok/actions/runs/48957058792):
  Product/ProductVariant retry after a durable write and before acknowledgement,
  plus exact committed SalesChannel delivery through the configured Iggy host;
- retain broker evidence for locale fan-out; the
  [owner-to-Index fixture](m7-product-materialized-query-freshness-postgres-harness.md#scenario-3-productupdated-locale-fan-out)
  covers the durable ledger, Outbox relay and repeated Index application;
- complete Storefront Product/ProductVariant/SalesChannel query parity and cutover evidence.

## M9.1 Product write-cost pilot

The build mode of [the disposable PostgreSQL runner](../../../../scripts/ci/run-m7-direct-postgres.sh)
also executes the Distribution freshness test and archives `product-write-pilot.json`
separately from the Direct read profile. It measures one Product vendor edit with one writer:
full Product command wall time, committed locale and variant ledger rows, and per-locale
relay-to-outbox publication and first durable Index application wall times. It verifies two
live locale updates and one retained locale tombstone, no variant rows, deduplication, and
an idle relay after restart. The prebuilt Direct-only runner mode omits this extra test.

This is not a throughput or percentile estimate. It does not measure Pricing, SKU edits,
contention, WAL, broker ACKs, or production write cost.

## Maintainer verification

Commands for a disposable PostgreSQL test stand:

```bash
RUSTOK_INDEX_TEST_DATABASE_URL=postgresql://... \
  cargo test -p rustok-distribution --features mod-product \
  --test product_linked_target_recreate_postgres -- --nocapture
RUSTOK_INDEX_TEST_DATABASE_URL=postgresql://... \
  cargo test -p rustok-distribution --features mod-product \
  --test product_linked_target_availability_equivalence_postgres -- --nocapture
RUSTOK_INDEX_TEST_DATABASE_URL=postgresql://... \
  cargo test -p rustok-distribution --features mod-product \
  --test product_linked_target_replay_redelivery_postgres -- --nocapture
node scripts/verify/verify-index-link-target-availability.mjs
node scripts/verify/verify-index-linked-target-recreate-postgres-harness.mjs
node scripts/verify/verify-index-linked-target-availability-equivalence-postgres-harness.mjs
node scripts/verify/verify-index-linked-target-replay-redelivery-postgres-harness.mjs
node scripts/verify/verify-index-source-replay-contract.mjs
node scripts/verify/verify-index-linked-target-query-freshness.mjs
node scripts/verify/verify-index-product-materialized-query-freshness.mjs
node scripts/verify/verify-index-query-contract.mjs
cargo check -p rustok-index --all-targets
cargo check -p rustok-distribution --features mod-product --all-targets
git diff --check
```

### M8 localized scope on the current owner graph

`localized_m8_scope_uses_current_owner_links_in_a_query_only_runtime` extends
the PostgreSQL harness with actual Product, ProductVariant and SalesChannel
snapshots. A French request displays English fallback copy while an escaped
root pattern can match an Italian translation. The Variant and SalesChannel
scopes are separate Product links. A higher unmatched SKU is still projected,
but cannot change `MAX` ordering; an unscoped control reverses that order.

When one Product's Variant and SalesChannel become stale, the composed
query-only runtime excludes the Product from its cursor and exact total.
Refreshing only SalesChannel leaves it excluded; refreshing the Variant allows
it back with current linked values. This is non-serving Index evidence using
SKU order, not an effective price projection or a Storefront cutover.

### M8 frozen base price comparison

With `mod-pricing,mod-region`, the PostgreSQL harness also calls Pricing for
one admitted Channel and currency and loads the result into a disposable Index
schema. A channel override wins over that SKU's default; a cheaper wrong-channel
row and a different currency do not enter the frozen snapshot. Product A has a
cheap unmatched Variant: it ranks first without a Variant scope, but second
with the scope, after Product B's exact USD 15.25 cursor. Both Variant prices
remain visible in the result projection.

The fixture copies one immutable Pricing snapshot and uses the normal Index
mutation and query ports. It pauses the revision query under a real PostgreSQL
lock, commits a new price and revision, and proves the in-flight read returns
the old pair intact. A new read returns the new pair; deleting the last base
price keeps an advanced revision with no amount. A separate fixture verifies
revision 1 for an untouched SKU and failure when the revision migration is
missing. These checks do not assign Price freshness to Product revisions,
publish a live Price source, or establish cutover or expiry semantics.

The Pricing refresh-checkpoint regression installs the follow-up migration on
an existing revision, rolls back a completion, then blocks completion behind a
price writer. The stale completion cannot clear the writer's next revision.
Completing the latest revision drains the SKU, and a Variant cascade reopens it
at the next revision. This proves the PostgreSQL handoff, not a live consumer.

The explicit Pricing adapter takes an owner-admitted snapshot and writes one
tenant-scoped Index batch with a stable key per Variant, Channel ID/slug and
currency. An absent base price tombstones that price key only; it does not
delete the Product/Variant, and an older previously unapplied snapshot cannot
resurrect it. The PostgreSQL regression covers the normal Index query, a
duplicate, a stale upsert after deletion, another currency remaining visible,
and restoring a price at a higher revision. The adapter does not acknowledge
the Pricing checkpoint, since one scope does not prove that every configured
scope committed. It is not registered in the storefront or background runtime.

The explicit pending-batch reconciler also verifies that snapshots in the
fixed scope set agree on the tenant, SKU membership and exact revision. A
fixture forces the EUR Index write to fail after USD commits. Pricing remains
pending; the retry handles the duplicate USD mutation and completes only after
EUR commits. A later scoped deletion also completes without touching the other
currency. The reconciler also rejects a missing or incomplete configured scope
set and withholds completion if the configuration identity changes while a
projection is being written. These are not automatic work discovery,
destination binding, or authority for removed Product Variants.

A discovery regression pages the real Product owner through a Variant with
no pending Price into the next pending SKU, with a foreign tenant's Price
present in the same database. The foreign SKU cannot enter the page. The
Product's later deletion appears as a retained hint with no live parent, and
the Pricing checkpoint stays pending. No scheduler or delete application is
implied by the discovery hint.

A one-page runner limits refresh to the discovered live SKU/parent/revision
tuples and owner-proven deleted SKU revisions. The PostgreSQL regression
proves that a racing newer price stays pending and another SKU under the same
Product is not written ahead of its own page. An empty work page still advances
the scan. A foreign scope or removal of a live Variant is refused.
The runner reloads a retained Product deletion before checking the exact
Pricing revision and the absence of any base row in any channel or currency.
A delayed Pricing delete leaves work pending. In the actual cascade case the
Price tombstone commits and the checkpoint advances; an old unseen upsert
cannot restore the price. No scheduled actor or serving route selects it.

The destination regression uses two valid Index schemas in the same database.
A missing destination binding, a different provisioned UUID, and a temporary
shadow inbox all prevent application and leave Pricing pending. Correct routing
commits. Identity verification, schema registration, inbox and record writes
share the same PostgreSQL transaction. The explicit snapshot-only adapter
remains a non-acknowledging diagnostic path; this is not a live cutover.

The PostgreSQL background regression drives a real ModuleWork scheduler with
an explicit test authority, installed destination and tenant config. It checks
opt-in, duplicate lease refusal, expiry, retry without changing the cursor
when current authority refuses, resumption, and a complete sweep resetting
the cursor. Production host registration and service-grant provisioning are
not enabled by this adapter.

### M8 current base-price admission

The opt-in PostgreSQL Price comparison composes the native Product Variant
identity, Pricing revision and active Channel selector relations in the same
snapshot as Index page and count. The operation binds one verified Channel
ID/slug and currency. A newer Pricing revision hides a stale amount before
filtering, ordering, cursor creation and exact count; reapplying the current
Price can restore it at its new rank. A renamed or inactive Channel no longer
admits rows for the old selector, even if the Pricing revision is unchanged.

The PostgreSQL fixture compares two actual Pricing amounts, a write before
refresh, restoration on the second cursor page, and Channel deactivation
and rename. This proves scoped Price row admission, not Product visibility,
catalog completeness, cross-database federation or a storefront cutover.

### M8 current Price ordering by matching Variants

A separate PostgreSQL comparison links disposable Product and Variant rows to
the real Price projection. For a fixed native Channel and currency, it sorts
Products by the minimum among matching Variants and checks each page, the
exact count and the Decimal cursor against a reduction of Pricing's owner
snapshot. A cheaper non-matching sibling changes the unrestricted order, but
not the scoped order. After an owner write, the Product with a stale referenced
price is absent rather than ranked by its old price or by a sibling. Refreshing
only Price restores it in its new position without rewriting the links.

The same comparison deletes the eligible prices while leaving a different
currency and a different Channel in Pricing. Unrefreshed prices and dangling
links do not turn a Product into a valid unpriced result. Once the owner
snapshot proves absence and the fixture removes those links, a query that
allows unpriced Products keeps them after priced ones; a price-scoped query
still excludes them. A real zero remains a matching Decimal cursor value,
not missing data.

Distribution derives the Variant-to-Price observations from the same typed
Pricing snapshot as the Price mutations, with one scope, Product and Variant
identities, and the exact observed Pricing revision even for an absent amount.
Another currency gets a different key; a retained Product deletion supplies
no live link observation. The planner never infers absence from missing Index
rows and does not mutate any store.

The fixture uses those observations to construct disposable graph edges.
The non-serving PostgreSQL owner fence checks and share-locks the exact active
Channel ID/slug, tenant Variant and parent Product, and tracked Pricing
revision in the caller's transaction. Contested row locks are refused without
waiting. An untracked baseline absence has no counter to lock, so it is
refused rather than authorized. The explicit native Pricing preparer can
create that counter for a live SKU observed at revision 1, with no price.
It validates the Channel and SKU parent, rejects a shadow Pricing schema,
and never overwrites a counter. The first concurrent Price write waits and
advances the counter after preparation; a stale snapshot cannot restore
revision 1. The preparer does not certify absence, and an exact scoped Index
tombstone and delivery receipt are still required. The fixture checks that
concurrent owner writes cannot pass the fence, a changed price or renamed
Channel invalidates
the old plan, and a refreshed Pricing plan is accepted.

The delivery fence uses the configured Index storage identity and the same
canonical Price deliveries as the writer. In the owner-fenced transaction it
requires both an exact terminal receipt and the current entity version and
fingerprint. An absent price requires the current scoped tombstone. A receipt
cannot establish readiness when its row is missing or superseded, and one
currency cannot prove another. Tests also verify that a different destination
is refused and use the proven tombstones in the transaction that removes
disposable graph links.

The owner relations used by both the query and the delivery fence require their
table names to resolve to the selected PostgreSQL schema, not a search-path
fallback. Temporary copies of Pricing revisions, Product/Variant or Channel
rows cannot prove readiness even with an exact receipt in the intended Index.
A comparison through a shadowed Pricing relation admits no Price rows.

An explicit non-serving preparation step commits Pricing baselines, Index
schema registration, exact Price mutations and their verified receipts in
one native PostgreSQL transaction. It leaves Pricing acknowledgement and
graph edges untouched. The fixture forces a Price write failure and verifies
that no baseline, schema, entity or receipt survives it. Retrying is safe;
a snapshot superseded by a first price cannot prepare the old absence.
Success records preparation only. A later graph write must fence the owners
and deliveries again in its own transaction.

The explicit membership writer uses a separate
`rustok-pricing/variant-base-price-link` schema. It holds the same owner and
delivery fence in the transaction that registers the schema and applies the
exact link revisions. A scoped row with no target means confirmed absence.
A missing or stale row is not an absence proof. Repeated delivery does not
duplicate membership, and a stale observation cannot restore an old edge.
Product and Variant records are not rewritten.

An explicit same-schema query admission rule for that membership separately
checks its owner revision and current Price revision inside page and count.
A live Price requires exactly its one declared edge and matching scope; a
scoped tombstone requires the absence of an edge. A physically missing edge
or tombstone is not an unpriced result. The PostgreSQL comparison covers
confirmed no price, positive and zero prices, an owner write before refresh,
and the loss of an edge or tombstone. No worker, hosted query admission,
catalog completeness or storefront routing is implied.

A bounded Product comparison also follows the stored scoped edges when
sorting by the minimum amount. A matching scope selects its unique optional
Price; another SKU's lower price cannot determine the order. The Product
page and count exclude stale or broken membership. Price delivery alone does
not restore a Product until its scoped links are current. Confirmed absence
sorts after priced Products in ascending order, with genuine zero still
encoded in the cursor. The comparison roots use membership read through
the native Product Variant replay port, rather than reconstructing membership
from Pricing. The fixture roots are not an installed relation source.

### One-command M8 base-price evidence

From the repository root:

```sh
bash scripts/verify/run-index-m8-price-evidence.sh
```

The runner provisions a private PostgreSQL cluster with `initdb`, `pg_ctl`
and `psql` on the path (or locates them through `pg_config`), then removes
the temporary cluster. To use an existing disposable PostgreSQL 16+ test
database instead, pass `RUSTOK_INDEX_TEST_DATABASE_URL` explicitly. It never
falls back to `DATABASE_URL`.

The single run verifies the Index engine's default checks, the PostgreSQL
reference comparisons, and the end-to-end Product/Pricing packet. The latter
reads live owner membership and prices and exercises refresh, delivery,
saved links, freshness, sorting, continuation and count in PostgreSQL.
The same scenario pages through the actual Direct Product catalog port for
one public channel, then compares Index order, cursor and count over that
bounded selection against current Pricing amounts before and after a price
change. A Product hidden from the channel stays out of the comparison even
with a current zero price. Direct supports timestamp sorts, not a price
sort, so Product supplies visibility and Pricing supplies the price-order
reference; the scenario does not claim mounted price-sort parity.
A failed phase stops the run with its failure status. The combined log
and PostgreSQL startup log are retained under
`target/verification/index-m8-price/` (override with `RUSTOK_INDEX_M8_OUTPUT_DIR`).

This is the base-price gate, not the full M8 commerce roadmap, mounted
storefront parity, or permission to switch away from Direct.
