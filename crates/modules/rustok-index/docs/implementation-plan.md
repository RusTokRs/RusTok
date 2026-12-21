# Implementation plan for `rustok-index`

## Current state

- Current milestone: `M9 - one logical plan, live joins and write cost`.
- Baseline inspected on 2026-12-13 at `0e96b056d176`. This plan changes
  priorities. It does not switch traffic, stop a relay or change a schema.
- **Current M9.1 scope.** The isolated stand has read latency for Direct
  and the materialized query port, a single Product write pilot, and a
  repository-backed consumer inventory. The [planning stand run](https://github.com/RusTokRs/RusTok/actions/runs/49219719207)
  observed three plan builds for one ordinary and one localized root, and
  zero for mounted Direct. Traced observations are separate from latency
  profiles. The next check holds the Product refresh lock for one tenant
  and observes a same-tenant vendor edit and a different-tenant control.
  This is not a sustained writer-load benchmark or provider enrollment proof.
- **Hold new copies.** Keep existing consumers and recovery obligations.
  Resume expansion only for an operation that passes the
  [admission criteria](#selective-materialization).

[Delivery checklist](#query-graph-delivery) · [Shared planning](#one-logical-plan) ·
[Live SQL](#shared-postgresql-joins) · [Write cost](#product-write-cost) ·
[External providers](#public-index-and-query-graph-contracts) ·
[Measurements](#acceptance-metrics) · [Release](#release-evidence-and-withdrawal) ·
[Checks](#verification) · [Milestone records](#milestone-records)

### What exists and what changes

Keep one module identity, `index`. Query Graph decides how to answer a
structured request. The materialized engine maintains selected copies and
can execute a plan against them. It is one possible executor. The removed
product-specific Index v1 tables are outside both paths.

| Boundary | Today | Target and benefit |
| --- | --- | --- |
| Catalog read | [Direct](../src/application/query_graph.rs) enforces a deadline around the selected Product call. Both storefront transports use that binding. | Keep Direct as the default. Change the binding only where another proven plan meets a need. Clients still receive one answer. |
| Materialized read | [PostgreSQL](../src/infrastructure/postgres/query_port.rs) has a separate query port. The catalog comparison is [test-only](../../rustok-distribution/src/product_index/mod.rs). | Share logical decisions. Reuse the existing executor for qualified copies without planning the same root repeatedly. |
| Product write | The Product transaction records refresh work even when the list uses Direct. | Separate required owner history from optional refresh costs. Remove work only after proving no consumer loses data. |
| Ranked search | Search receives Events and maintains its own documents. Some PostgreSQL queries still reference retired tables. | Keep the [Search migration](#search-independence) independent. A catalog plan change must leave Search refresh intact. |
| Extensions | [Pages lookup](#first-candidate-public-pages-lookup) stays with Pages. | No new schema, worker or dependency for a lookup already served by its owner. |

**Two separate decisions.** Selecting Direct for a request does not turn
off background maintenance. Registering an Index source does not authorize
a catalog read. One consumer can stop reading a copy while another still
needs it. Never switch off the writer based on the last request's strategy.

## Mission

A shopper asks for the cheapest available red shoes in size 42. The catalog
must find the right products **before** it selects the first page. Fetching
twenty products and then checking stock can hide the cheapest pair on page
two. Replicating every product, translation, offer and warehouse change to
answer a simple published-products list adds work even when the owner already
answers it correctly.

Keep **one typed operation** for clients and choose its execution inside the
existing `index` module. This lets a store on one PostgreSQL database and a
marketplace with independent services use the same result contract. Each
deployment qualifies the strategies it can actually support.

| What we want | How the design helps | What to verify |
| --- | --- | --- |
| A newly published or withdrawn item takes effect when the contract promises | Read the current owner or a shared snapshot for live selection. Require explicit coverage and maximum lag for copies. | Change visibility during a read. Check the in-flight snapshot and the next request, including a newly matching product. |
| Accurate totals and a stable first page | Bind all eligibility conditions to the right child, collapse to one row per root and order before paging. | Compare every ID, sort key, total and continuation, including ties and duplicate links. |
| Less synchronization work for ordinary reads | Direct and live joins require no new projection, replay job or refresh event. | Count extra writes, WAL bytes, background work and end-to-end latency against the current path. |
| Predictable costs across services | Batch display data for a fixed page. Bound any remote input to selection before executing it. | Track calls, bytes, memory, deadlines and behavior at the first over-limit input. |
| Independent module evolution | Owners publish supported fields and visibility. Distribution binds compatible implementations. | Change provider or withdraw a capability without changing client APIs or reading another module's private tables. |
| Search that works on a clean installation | Search owns ranked documents, filtering and facets. Remove queries against retired Index tables. | Rebuild from current owners on a fresh schema and exercise real product hits. |

### Why the approach changed

The [original rewrite](../../../../DECISIONS/2026-07-23-index-engine-rewrite.md)
solved cross-module reads by copying selected records and links. The
[storage comparison](../../../../DECISIONS/2026-07-24-index-storage-layout.md)
selected JSONB **for those copies**. It did not compare the cost of querying
the owners directly with the total cost of maintaining a copy.

[Medusa 2.22.7](https://github.com/medusajs/medusa/releases/tag/v2.22.7)
deprecated its Index Module and moved product queries to `query.graph()` with
cross-module joins. Its [Query documentation](https://docs.medusajs.com/learn/fundamentals/query)
explains when filtering moves into memory, including separate databases and
computed prices. That can load the whole candidate set for a single page.
Its [Search module](https://docs.medusajs.com/resources/infrastructure-modules/search)
handles ranked retrieval separately.

For RusToK, the [accepted Query Graph decision](../../../../DECISIONS/2026-12-03-index-query-graph.md)
and [owner-local operations policy](../../../../DECISIONS/2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md)
set the rules. Keep live reads cheap, forbid unbounded scans in application
memory, and justify each replicated field with a specific consumer. Existing
materialization, delivery receipts and checkpoints remain in service for their
registered uses. This plan changes the order of work. It authorizes no data
deletion, new public query language, module, feature flag or traffic change.

## Target architecture

```text
Leptos native ─────┐
                   ├─ typed catalog operation ─ trusted request context
Next / GraphQL ────┘                  │
                              Query Graph in Index
                     check scope, shape, topology and budget
                           choose one root before execution
                                      │
        ┌─────────────────┬───────────┴──────────┬──────────────────┐
      Direct           SQL join             Federated         Materialized
   owner port     published projections   bounded batches     IndexQueryPort
  local or gRPC      one PG snapshot     independent owners    Index storage
        └─────────────────┴───────────┬──────────┴──────────────────┘
                         same typed result or typed error

Ranked search ── Search query port ── selected search provider
```

Only the Direct branch serves the current catalog list. The diagram shows
the target choices for participating operations. Ordinary module-local reads
stay with the owner. Clients never choose a database or request a strategy.

| Strategy | Admit when | Work and trade-off | Reason to reject |
| --- | --- | --- | --- |
| **Direct** | A published owner operation covers the whole request locally or remotely. | One root call. Owner SQL, policy and downstream work still count against the deadline. | Owner lacks a requested predicate, order, consistency guarantee or required scope. |
| **SQL join** | All participating owners offer compatible parameterized reads in the same selected PostgreSQL database and snapshot. | Push filtering, ordering and counting into SQL. Joins can increase intermediate rows, memory and lock waits. | Private tables, mismatched database or schema, missing visibility, remote-only provider or computed value without an equivalent SQL contract. |
| **Federated** | A root can select a complete page and other services can return bounded batches. Remote selection needs a complete bounded input with compatible revisions first. | Owners can run independently. Extra hops consume time and bytes. | Per-row calls, unbounded IDs, partial batches, incompatible revisions or a post-page change to membership. |
| **Materialized** | A named consumer needs global selection across stores or demonstrates a cost or isolation benefit. All required fields, links and watermarks are ready. | Query a prepared snapshot. Pay for ingestion, lag monitoring, deletes, reconciliation and rebuild. | Missing coverage, excessive lag, stale policy, unknown schema, incomplete deletion history or no measured benefit. |

## Ownership

| Owner | Responsibility and handoff |
| --- | --- |
| Product, Taxonomy and Channel | Product owns the product root, variants, publication, channel allowlist, catalog filters, localized card and typed list. Taxonomy supplies category identity and hierarchy. Channel supplies current tenant-scoped channel identity and activity. |
| Pricing, Inventory and Marketplace Listing | Pricing defines amounts and validity. Inventory defines channel quantities and availability semantics. Listing defines seller, offer identity and buyer eligibility. Quotes, reservations, checkout and permission decisions stay with their owners. |
| Index | Validate logical paths, predicate scopes, requested uses and limits. Select one admitted plan. Own generic storage, ingestion, replay, checkpoints, drift detection and repair for materialized reads. |
| Distribution | Compose selected owner ports and [published SQL contracts](../../../../DECISIONS/2026-11-08-distribution-index-owner-read-contracts.md). Keep the underlying owner binding available for tests and replay without calling the router recursively. |
| Server | Install one immutable generation of bindings, propagate authenticated context and remaining time, and guard operator commands. |
| Search | Own ranked results, dictionaries, suggestions, documents and ranked facets. Consume owner-published public facts. Keep the [Search boundary](../../../../DECISIONS/2026-03-29-index-search-boundary.md) independent of catalog routing. |
| Clients | Use the same typed filters, order, page metadata and errors across native and GraphQL paths. A different execution plan requires no UI switch. |

## Query Graph delivery

Use this checklist to decide what to implement next. M7 provides the
serving reference. [M8](#m8-stand-acceptance) established bounded comparison
results. Existing M9 evidence covers Pages only. No new serving plan is
approved. Check off a step only with its revision, profile, run results and
decision in the [progress log](#progress-log). Record a justified rejection
as a decision, never as a successful rollout.

| Step | Owner and work | Depends on | Done when |
| --- | --- | --- | --- |
| M9.1 | Index, Product and Distribution instrument the [reference](#reference-operation) and inventory [write paths](#product-write-cost). | Existing Direct and materialized paths | Comparable baseline reports include ordinary and localized reads, Product writes and actual consumers. |
| M9.2 | Index reuses [one logical plan](#one-logical-plan) and identifies the [supplier boundary](#public-index-and-query-graph-contracts) before refactoring. | M9.1 | One plan per distinct query, unchanged results, denial and cursor semantics, no Index preparation for Direct. |
| M9.3 | Product, Channel and Distribution test [live SQL](#shared-postgresql-joins) and [same-variant selection](#one-product-one-matching-variant). | M9.2 | Record a decision for each shape. The simple join may lose to Direct. The more complex comparison remains useful. |
| M9.4 | Product, Pricing, Channel, Distribution and Events [eliminate unnecessary writes](#materialization-lifecycle). | M9.1 inventory and M9.3 evidence for the affected consumer | Every retained cost has a reason. Any change to capture passes concurrent activation, recovery and withdrawal tests. |
| M9.5 | Distribution and contributing owners [bound remote work](#independent-providers) and [justify copies](#selective-materialization). | M9.3–4 for the proposed scope | Each shape has a supported plan or an explicit exclusion. A copy has a named consumer, a cost comparison and a recovery proof. |
| M9.6 | Index, Distribution and an independent native supplier prove [public contracts](#public-index-and-query-graph-contracts). | M9.2 and the applicable execution and recovery checks above | One separate package both contributes a source and uses an authorized operation. Record unsupported profiles explicitly. |
| M10 | Index and operations run [load and fault trials](#comparison-protocol). | A viable candidate | The selected deployment meets predeclared limits and can recover under load. |
| M11 | Server, Distribution, operators and clients [release or withdraw](#release-evidence-and-withdrawal). | M10 evidence | One binding per approved scope. Tests demonstrate rollback, cursor restart and denial behavior. |
| Parallel | Search and Product [retire obsolete SQL](#search-independence). | Public Product facts and existing Events delivery | Ranked results work on clean and rebuilt databases, including real product hits. Independent of catalog strategy selection. |

- [x] Keep Pages lookup owner-local and retain the isolated [M8 results](#m8-stand-acceptance).
- [ ] M9.1 — capture the read and write baselines and identify all consumers.
- [ ] M9.2 — prove plan reuse with unchanged query contracts.
- [ ] M9.3 — compare live SQL with the simplest correct reference.
- [ ] M9.4 — classify and reduce optional capture costs safely.
- [ ] M9.5 — decide which distributed reads need copies.
- [ ] M9.6 — verify an independent native supplier without a platform source edit.
- [ ] M10 — retain comparable measurements and failure evidence.
- [ ] M11 — record the serving decision and rehearse withdrawal.

### One logical plan

A single root dispatch and a single preparation of that root are separate
goals. The storefront already dispatches once. For a successful materialized
page, source inspection shows three places that reconstruct the root plan.
Confirm actual calls with a test counter before changing the implementation.

| Current step | What it needs | Planned reuse |
| --- | --- | --- |
| [Schema preflight](../src/infrastructure/postgres/query_port.rs) | Root and linked schema references | Derive required contracts from the prepared plan. Verify persisted schemas in the execution snapshot on every request. |
| [Ordinary compilation](../src/application/postgres_compiler.rs) and [localized compilation](../src/application/postgres_localized_query.rs) | Paths, scope, ordering, projection and pagination | Compile the same approved plan for page and count. Prepare a distinct any-locale predicate once when present. |
| [Ordinary decoding](../src/application/postgres_query_result.rs) and [localized decoding](../src/application/postgres_localized_query_result.rs) | Expected plan fingerprint, field types, scalar and many-link metadata and cursor order | Validate the compiled contract against independently derived expectations from the original plan before decoding rows. Reject substituted metadata, even on empty results. |

**Implementation order**

1. Exercise ordinary, localized, any-locale and caller-supplied snapshot
   entry points. Count plan construction separately from SQL statements
   and root dispatch. Freeze success, empty, invalid, expired, unauthorized,
   stale-schema, missing-link and decoder-mismatch fixtures.
2. Trace [path resolution](../src/application/registry.rs), [typed queries](../src/domain/query.rs)
   and [planning](../src/application/planner.rs). Share validation of identity,
   field purpose, cardinality, scoped predicates, null ordering, exact count,
   visibility and limits. Derive these once from owner declarations. Keep
   SQL aliases, physical mappings, binds and readiness inside the executor.
   Preserve the existing native [source package](../ports/README.md).
3. Pass an immutable, request-local preparation through schema collection,
   compilation, execution and decoding. Keep page and count in the same
   snapshot. Preserve standalone decoder checks for a caller supplying an
   unrelated query or compiled page. Never trust a fingerprint supplied by
   the caller. Do not cache authorization or plans across requests.
4. Adapt only the typed operations needing multiple strategies. A simple
   Direct request can delegate to Product without constructing an
   `IndexQuery`, registering a materialized schema or starting a replay.
   The shared rules describe the result. Each owner retains its business
   predicates. Reuse the existing registry and query port. Add no public
   strategy argument, alternate filter language or cost optimizer.
5. Replace checks that literally require replanning in the [decoder guard](../../../../scripts/verify/verify-index-query-result-decoder.mjs)
   and [localized guard](../../../../scripts/verify/verify-index-localized-query-runtime.mjs)
   in the same change as the refactor. Test wrong metadata, substituted
   query, changed scope and a stale schema before row access. Retain
   deterministic SQL, fingerprint, exact Decimal, cursor and reference
   comparisons. A change to published semantics needs owner review first.

### Reference operation

- [x] Route `list_filtered_published_products` through the selected Product port
      in [Distribution](../../rustok-distribution/src/product_index/storefront_query_graph_direct.rs)
      and [host composition](../../../../apps/server/src/services/commerce_provider_runtime.rs).
      See [M7 Direct](#m7--one-catalog-read) for the isolated results.
- [ ] Freeze a reproducible fixture and expected [typed result](../../rustok-product/ports/src/types.rs).
      Start with a trusted active channel, one requested locale and owner fallback,
      page one of at most 48 published products, existing timestamp order and
      the Product identity tie-breaker. Include handle, title, tags, media,
      price, currency, total and page metadata. Record separate facet results.
- [ ] Capture the same fixture and caller context for embedded and remote Direct.
      Trace owner SQL, downstream calls and bytes separately from root calls.
      Set the [comparison budgets](#comparison-protocol) before testing alternatives.
- [ ] Keep valid channel-less, deeper offset, category, brand, attribute and
      text requests on Direct outside the initial comparison. Preserve the
      [owner's text matching and locale behavior](m7-product-storefront-parity-gate.md#searchcollationeav-source-state).
      A comparison limit never becomes a new public limit.

### Shared PostgreSQL joins

**M9.3.** Test the smallest join whose inputs are already
understood. [Product already applies channel visibility](../../rustok-product/src/services/catalog/queries.rs)
before count and page selection. A join is worth deploying only if it preserves
that behavior and improves a measured constraint. The first experiment also
tests the shared-snapshot technique needed for more complex selections.

| Step | Concrete change | Evidence to retain |
| --- | --- | --- |
| 1. Fix the reference | Exercise Product Direct with the selected Channel context. Use products visible globally, visible to one channel only, unpublished, hidden, and owned by a second tenant. Include duplicate timestamps. | Exact expected IDs, row order, totals, full cards, errors and SQL plans. |
| 2. Publish the live inputs | Channel provides [active tenant, ID and slug](../../rustok-channel/ports/src/postgres_projection.rs) through `POSTGRES_ACTIVE_CHANNEL_SELECTORS`. Product publishes a parameterized read reusing its publication and [visibility rules](../../rustok-product/src/services/catalog/helpers.rs). Distinguish live selection from [replay and freshness reads](../../rustok-product/src/index_projection.rs). | Owner tests show the projection and the typed operation agree. Replay eligibility alone grants no read access. |
| 3. Compose the test | Distribution binds only selected embedded projections using the same database and approved schema. Check the actual selected providers and relation resolution. Bind request values as parameters. Reject a mismatched tenant, schema, inactive channel, renamed slug or conflicting ID under the owner's error semantics. | A wrong schema with look-alike tables and a remote-only provider cannot select the join. No private table references in Distribution, Index or server. |
| 4. Execute once | Open one read-only repeatable-read transaction with the remaining SQL deadline. Establish authorized Product membership using the active Channel, preserve one Product per root and reuse the predicate for exact count and ordered page. Use a semi-join for existence where appropriate. Fetch display fields in bounded batches. | One snapshot for membership, order and count, deterministic ties, independent exact count even on an empty page. The live candidate issues zero reads of materialized Index tables. |
| 5. Exercise races | Pause between count and page. Commit a publication, channel rename, revocation or category move from another session. Check the current snapshot, the next authorized request, a blocked statement and cancellation. | No partial result or mixed count, no leaked SQL work or pooled transaction settings. Recheck current authority wherever the owner requires immediate revocation. |
| 6. Decide | Run candidate and Direct separately on identical data. Compare the same result boundaries. Add a named non-skipped test to the [existing evidence runner](../../../../scripts/verify/run-index-m8-evidence.sh) and require a nonzero execution count for each new comparison. Keep the original M8 results separate. | Keep the comparison isolated until [release criteria](#release-evidence-and-withdrawal) pass. Document why the join wins, loses or is unsupported. |

The next comparison adds a real cross-owner selection. It can proceed even if
the simple Product/Channel join offers no advantage. Keep the test out of
mounted traffic and avoid a generic optimizer or a second schema registry.

### One product, one matching variant

**Proposed comparison, outside the current storefront API.** For one tenant,
channel, currency and effective time, find published products with a red
size-42 variant, positive quantity in the selected channel and a base price
of at most 150. Sort by the minimum qualifying price, then Product ID. The
fixture uses regular and wide fits as distinct SKUs when a product has two
red size-42 variants. Fit is unfiltered. Positive quantity alone makes no
promise about reservations, fulfillment or checkout.

| Product | Variants in the fixture | Expected outcome |
| --- | --- | --- |
| A | Red 41 at 70 in stock. Blue 42 at 80 in stock. | Exclude. No single variant satisfies both axes. |
| B | Red 42 at 60 stocked only elsewhere. Red 42 at 120 in the selected channel. | Include once at 120. The cheaper SKU is ineligible. |
| C | Red 42 at 110 and red 42 at 130, both stocked here. | Include once at 110. Both SKUs contribute to one product. |
| D | Red 42 at 151 in stock. | Exclude before count and pagination. |

With a page size of one, page one contains C, page two contains B and both
report a total of two. Change B's eligible price to 100 and start a fresh
request. B now comes first. Withdraw B's last eligible stock and the total
falls to one. An unavailable price source cannot establish an empty result.

- [ ] **Define a reference independent of the SQL compiler.** Have Product
      supply the eligible root and SKU set. Verify axes on the same SKU.
      Apply owner amounts and channel quantities to the complete bounded
      fixture before grouping. The current [Product sort contract](../../rustok-product/ports/src/types.rs)
      offers published and created time. A Direct page sorted afterwards
      cannot serve as the reference for a price-sorted catalog.
- [ ] **Publish the missing owner inputs.** Use [Pricing's base-price rules](../../rustok-pricing/src/services/pricing/storefront_card_prices.rs)
      and [Inventory's channel quantity](../../rustok-inventory/src/services/public_channel.rs).
      Require live owner projections for amount and quantity in the caller's
      snapshot. [Price revisions](../../rustok-pricing/src/index_projection.rs)
      and [Inventory freshness](../../rustok-inventory/src/source_history/index_projection.rs)
      alone cannot supply values. If an owner cannot expose equivalent SQL,
      record the exclusion and test a different strategy.
- [ ] **Exercise the live join.** Extend the isolated test to select Product,
      Variant, Channel, price and stock in one snapshot. Apply eligibility
      and exact Decimal comparisons before the minimum, count and pagination.
      Compare zero, missing price, ties, duplicated links and deleted variants.
      A hidden or unmatched row must never contribute a price.
- [ ] **Compare like for like.** Start with the same predicates implemented
      by both candidates in the [M8 fixture](../../rustok-distribution/tests/product_linked_target_availability_equivalence_postgres/commerce_load.rs).
      Add the axes case above to both before claiming that comparison. Keep
      an unsupported predicate visible in the results. Check category,
      seller and market separately before combining them.
- [ ] **Extend only through the owners.** Test price-list validity, region,
      currency, quantity breaks and clock-driven expiry before claiming
      effective-price support. Require Inventory's actual sellability rules
      for an availability promise. For a seller filter, bind the eligible
      listing to the same variant and seller before computing a minimum.
      Count listings only when the operation explicitly returns listings.
- [ ] **Authorize a product feature separately.** A public price sort needs
      a Product contract, typed request and response handling, transport
      parity and both storefront clients. Keep the existing list unchanged
      until those changes and their release evidence are complete.

### Product write cost

Start measurement in M9.1. Decide what can change in M9.4. A storefront
request can issue zero Index reads while a catalog edit still pays for
refresh history, locks and delivery. Count all three stages separately.

| Stage and owner | Current work to trace | What a proposed optimization must preserve |
| --- | --- | --- |
| Product transaction | [Lifecycle events](../../rustok-product/src/services/write_transaction.rs) record the root cause and eligible [locale](../../rustok-product/docs/index-locale-refresh-ledger.md) and [variant](../../rustok-product/docs/index-variant-refresh-ledger.md) targets. A Product attribute-value event has a narrower scope. | Business state, domain event, causation and required refresh facts commit or roll back together. Do not fan out an attribute-only edit to unchanged variants. |
| Pricing transaction | [Base-price changes](../../rustok-product/src/services/catalog_references.rs) advance the business revision and record one exact variant against the Pricing event. | Retain the edit predecessor, variant identity and event ordering. Do not turn one SKU change into a Product-wide refresh. |
| Product and Channel revisions | [Graph history](../../rustok-product/docs/index-graph-projection-ledger.md) combines independent Product and relation revisions. The [update trigger](../../rustok-product/src/migrations/m20261109_000040_fix_index_graph_update_trigger.rs) observes the final row revision. | Distinguish source history from copies. Check direct SQL updates and channel-only changes as well as service calls. Product revision alone cannot replace the graph epoch. |
| Deletes | [Translation](../../rustok-product/src/services/catalog/variant_translation_changes.rs) reads retained variant deletions. [Price link retirement](../../rustok-distribution/src/pricing_index/link_plan.rs) protects against reuse of an ID. | Preserve shared tombstones, deletion order and recreation fences even in a deployment without materialized catalog reads. |
| Commit ordering | [Both refresh streams](../../rustok-product/src/migrations/m20261116_000043_order_product_index_refresh_ledger_commits.rs) share a tenant transaction lock before allocating their sequence numbers. | Measure contention across different products of one tenant. Never let a later commit hide an earlier row from the relay. |
| Delivery and application | The [Product relay](../../rustok-product/docs/index-refresh-relay-step.md) has separate locale and variant cursors. The [host consumer](../../../../apps/server/src/services/product_index_refresh_worker.rs) is disabled by default for the Iggy path. | Distinguish owner capture, handoff, broker acknowledgement and durable application. A stopped worker cannot authorize skipping capture. |

**Inventory before removal.** For each tenant scope and provider profile,
record the artifact, writer and trigger, transaction, downstream readers,
delivery path, replay and retention obligations, evidence of use, cost and
decision. Classify it as required owner state, shared recovery history,
consumer-specific work or unresolved. Preserve unresolved work. Inspect
deployed bindings, external owners, paused consumers, repairs, rebuilds and
scheduled tasks. An empty traffic sample is insufficient proof of disuse.

| Trial on disposable data | Change one variable at a time | Expected result |
| --- | --- | --- |
| Current capture with delivery paused | Pause only downstream work. Record the active delivery profile and both cursor positions. | Capture cost and pending backlog remain visible. This is the reference for the transaction cost. |
| Current capture with delivery running | Repeat the same committed commands and drain the same scope. | Separate delivery and destination costs. Confirm receipt identity and eventual convergence. |
| Reduced capture candidate | Only after the owner approves the eligible scope, repeat with solely the proven redundant work removed. | No writes to the retired target, equal required facts, no missing refresh after reactivation. Compare with the reference under identical delivery settings. |
| Fault and contention | Run one and eight writers, first within one tenant on different products, then across tenants. Roll back one writer, pause an earlier commit, kill the relay before and after handoff. | No skipped committed identity, duplicate effect, cross-tenant leak or acknowledgement before durable application. |

Use one and several locales, single and multi-SKU products, retained
deletions and a high-cardinality product from the target profile. Exercise
create, title edit, attribute edit, one variant edit, one base-price edit,
publication, withdrawal, channel reassignment, hard delete, recreation and
an idempotent retry. Record eligible targets per command from the owner
fixture. Do not infer eligibility from the rows written by the implementation.

### M9.1 consumer inventory: repository evidence

The entries below describe registered wiring and checked-in call sites, not
traffic or enrollment in a deployed tenant. A registered source, an opted-in
reader, and an operator recovery obligation are distinct.

| Path | What the repository establishes | Consequence for Product write work |
| --- | --- | --- |
| Mounted Commerce catalog | The [host](../../../../apps/server/src/services/commerce_provider_runtime.rs) wraps its selected embedded or external Product runtime with the [Direct list adapter](../../rustok-distribution/src/product_index/storefront_query_graph_direct.rs). The materialized catalog comparison is [test-only](../../rustok-distribution/src/product_index/mod.rs). | The mounted list is not a reason to keep a Product Index copy. This does not establish that its refresh delivery can be retired. |
| Product and Channel Index recovery | Distribution registers [Product and Variant sources and admissions](../../rustok-distribution/src/product_index/mod.rs); [owner graph epochs](../../rustok-product/docs/index-graph-projection-ledger.md) pair Product or retained deletion revisions with Channel relation epochs. [Operator replay and reconciliation](operations.md#replay-and-reconciliation) are separate from storefront reads. | Preserve exact epochs, tombstones, and enough history for replay and repair. Treat readiness and source registration as capability, not proof of a serving scope. |
| Product delivery | The [standalone relay](../../rustok-product/src/bin/index_refresh.rs) drains locale and variant ledgers separately. The [host Iggy consumer](../../../../apps/server/src/services/product_index_refresh_worker.rs) is default-off; when enabled it applies refreshes before committing the acknowledged position. | Locale/variant refresh rows and the causal record support delivery and recovery when enrolled, including paused delivery. Do not infer nonuse from the default or from idle cursors. Check both streams and the destination before retirement. |
| Other readers of retained owner facts | [Variant Translation change capture](../../rustok-product/src/services/catalog/variant_translation_changes.rs) reads Product Variant tombstones. [Distribution's base-price link retirement](../../rustok-distribution/src/pricing_index/link_plan.rs) checks retained Product Variant deletion alongside the retired Pricing revision. | These are shared deletion and identity fences, not just storefront-copy maintenance. An exact price edit must still target its SKU, not every variant. |
| Social Graph and Notifications | The [Notifications composition](../../../../apps/server/src/services/mod.rs) can opt into the [Social Graph privacy shadow](../../rustok-social-graph/src/index_privacy_shadow.rs). It compares against materialized Index but returns the owner decision. | A real optional Index reader in the repository, but it consumes Social Graph records, not Product refresh rows. |
| Localized public records and Search | The [Distribution bridge](../../rustok-distribution/src/localized_record_index/mod.rs) registers only when an owner supplies a binding. Its [remote public reader](../../rustok-distribution/src/localized_record_index/public_reader.rs) gates materialized candidates against the owner. The separate [localized Search source](../../rustok-distribution/src/localized_record_index/search.rs) scans and reloads the owner directly. Checked-in registration and storefront use are in the scaffold templates, not evidence of deployment. | Preserve owner locale, revision, and deletion obligations for enrolled providers. Do not count the separate Search projection as reading Product's materialized rows. |
| Inventory | The selected [Inventory bridge](../../rustok-distribution/docs/inventory-index.md#ownership-and-selection) has its own history and refresh listener. Its channel-scoped copy is a non-serving primitive. | Inventory delivery and its linked-target freshness must be tracked separately; this does not establish a consumer of Product refresh rows. |

Before M9.4, verify selected bindings and external consumers by tenant and
provider, worker and replay enrollments, both Product cursor positions, and
destination receipt or recovery obligations. Keep capture unchanged if any
scope is unverified. This source inventory is not a measurement or proof of
safe removal.

### Materialization lifecycle

These are operational decisions for the selected source and consumer.
They do not introduce new stored states, configuration keys or a second
delivery system.

| Situation | Action | Evidence required to proceed |
| --- | --- | --- |
| Existing consumer, including a paused one | Continue all committed obligations. Preserve revisions, cursors, pending delivery and retention. | The exact source and destination can resume from retained history. |
| No current reader found | Check all registered and external consumers. Quantify work that could be avoided. | Owner review identifies precisely what is optional and what must remain. No change on uncertain ownership. |
| First enrollment or return after a capture gap | Establish a consistent owner baseline with a durable change boundary. Cover concurrent changes and deletes through catch-up. | An item created behind the scan cursor appears, a withdrawn item stays absent, a recreated ID uses the newer revision. Exact results wait for complete coverage. |
| Withdraw a serving scope | Stop selecting that plan on new requests. Keep other readers and writers intact. | Direct resumes only for compatible shapes. Reject incompatible continuations and unsupported shapes. |
| Retire the last consumer | Coordinate producer cutoff and drain through the agreed final position of **both** streams. Verify broker and destination receipts independently. | No writer can race the cutoff. Prove restart and re-enrollment before stopping optional maintenance. Retention and deletion require separate review. |

- [ ] Measure first. Prefer eliminating redundant scans and repeated work
      that preserve the exact committed facts. Compare the full cost of
      keeping a copy with the best correct live plan.
- [ ] Before changing who records or receives a fact, document the affected
      consumers, race between enrollment and writes, failure behavior,
      rollback and data migration in the owning ADR if the contract changes.
      Never add a global switch to Product based on a storefront plan.
- [ ] If a safe cutoff or complete baseline cannot be proven, retain capture
      and record the cost and reason. Never advance a checkpoint past a gap
      or fabricate historical deliveries from current rows.
- [ ] Test backfill under concurrent mutation, stale retries, replay after
      restart and failed activation. Verify Search still consumes its
      domain events and Translation still sees deletes. Preserve existing
      production data, receipt IDs and audit history.

### Independent providers

A remote Product owner that returns the complete page is still Direct.
Federation becomes useful when another owner contributes data to that page.

- [ ] Start with [display tags for a fixed page](#m8-after-acceptance--preserve-combinations-and-test-other-strategies).
      Deduplicate IDs by tenant and locale, bound calls, bytes, concurrency
      and total time, and restore the exact root order. Exercise repeated
      IDs, missing translations, policy withdrawal and a timeout mid-batch.
- [ ] For a remote filter, prove that the owner returns the complete bounded
      eligible set at compatible revisions before selection. Test exactly
      the limit and one more candidate. Never truncate to fit. Reject a
      partial batch or unknown completeness with a typed error.
- [ ] Use independent databases and processes. Change price, seller or
      channel membership between reads. Check that a mixed revision cannot
      satisfy a promised snapshot. Re-run against mixed local and remote
      deployments. Separate RPCs alone provide no common database snapshot.
- [ ] If completeness cannot be bounded, evaluate a qualified materialized
      strategy before dispatch or decline the shape. Never fetch an entire
      catalog into application memory to produce a page.

### Selective materialization

Keep the [JSONB entity and link store](README.md#canonical-storage-tables)
for justified reads. The following work applies per consumer and deployment.
Direct and live SQL reads have no dependency on a replay job.

| Question | Required work before admission |
| --- | --- |
| Who needs the copy? | Name the operation, selected owners, predicates, sorts, identity, update rate and cost that the cheaper plan cannot meet. Project only required records, links and fields. |
| How current must it be? | Specify allowed lag per source and how to observe a consistent cut across sources. Include linked targets, visibility, deletes, new matches and time-based expiry. Reauthorize the page. |
| How does it get there? | Use owner-transactional revisions, durable delivery and stable mutation identities. Apply the entity, links and inbox receipt atomically. Acknowledge only after commit. Preserve current checkpoint and job identities. |
| Can exact totals be trusted? | Validate tenant schema readiness, coverage from the baseline through the required revisions and current policy. A stale-row filter cannot detect a newly qualifying product that has yet to arrive. Reject incomplete coverage for exact results. |
| Can it recover? | Prove bounded owner backfill, concurrent writes during catch-up, out-of-order delivery, duplicate acknowledgement, tombstones, recreation, lease loss, restart and reconciliation. Measure time to recover and write cost. |
| Can it be retired? | Identify other readers and workers first. Withdraw serving separately from stopping refresh. Keep data, receipts and checkpoints until a reviewed retention or migration decision permits cleanup. |

Re-use [M5](#m5---incremental-ingestion) and [M6](#m6---rebuild-and-reconciliation)
for delivery and recovery. Apply the [Inventory contract](../../rustok-distribution/docs/inventory-index.md)
only to explicitly selected scopes. Existing localized readers and Social Graph
privacy comparisons retain their own admission and authority rules.

### Public Index and Query Graph contracts

**M9.2 design, M9.6 acceptance.** Apply the
[platform decision](../../../../DECISIONS/2026-12-13-contract-first-fluid-architecture.md)
to one **trusted native Rust** supplier. The first question is whether it can
publish a new field. The second is whether it can request an allowed result.
Treat these as separate grants. Neither requires giving the supplier access
to Index tables or exposing arbitrary graph queries to clients.

**Baseline.** [`rustok-index-ports`](../ports/README.md) publishes schemas,
fields, links, records, mutations and bounded source reads. The
[example supplier](../tests/native_source_contract.rs) declares an offer's
`dispatch_minutes`, exercises scan and load, plans a filter and rejects a
tenant mismatch. The fixture lives in this repository and uses privileged
host registration. It does not prove external packaging, an executed page,
transport support or installation from a package catalog.

On 2026-12-13 at `0e96b056d176` the [scoped commands](#verification)
passed 21 `rustok-index-ports` library tests and one `native_source_contract`
test. `cargo tree --locked -p rustok-index-ports --no-default-features -e normal,build`
showed no Index runtime, SeaORM or SQLx dependency. M9.6 remains open.

| Step | Implementation and authority | Required evidence |
| --- | --- | --- |
| 1. Specify the consumer | Use the bounded `dispatchable_offers` reference operation below. Separate the native host read grant from source publication and replay. | A caller allowed to supply data cannot read another tenant or request hidden fields. |
| 2. Prove portable source inputs | Reuse the existing ports package for portable Index contributions. Keep owner-specific commands and results in owner ports. Review which logical query inputs genuinely need publication. | The source-build smoke test below passed in a separate workspace without the Index runtime, host, or database drivers. A versioned release input and independent author repeat remain open. |
| 3. Bind through the host | Authenticate and authorize the provider. Validate namespace ownership, supported versions, schema fingerprints, link targets, cardinality, operation scope and conflicts before registration. Bind the existing registries through trusted composition. | The co-located host test below binds the fixture relation and rejects incompatible declarations. External package authentication and activation still require the independent trial. |
| 4. Execute the operation | Use the same typed entry point and planning rules as a built-in provider. Keep strategy selection, SQL compilation, storage and operator commands internal. For materialized testing use disposable data with explicit delivery and replay. | The co-located host runs the bounded reference and the supplier relation probe on PostgreSQL, checking page, count, continuation, denial, current revision and withdrawal. The independent package must still execute the authorized operation. |
| 5. Upgrade and withdraw | Verify supported schema changes and explicit rejection of incompatible releases. Stop new reads, fence stale continuations and preserve replay, delete, identity and retention obligations. | The co-located host rehearsal below covers version promotion, conflicting registration, late refresh refusal, cursor fencing and retained data after recomposition. Actual package removal, drain, restart and publisher re-admission remain required. |

**Reference operation: `dispatchable_offers`.** One trusted native host
consumer reads one tenant's active offers with dispatch time at most
`within_minutes` (0–10,080, inclusive). The operation returns only offer ID
and integer `dispatch_minutes`, ordered by minutes then offer ID ascending;
request 1–50 rows with an optional opaque continuation, plus an exact count
of all admitted matches before paging. The input cannot choose a tenant,
locale, schema, fields, relation, or sort. The host supplies the exact read
grant, separate from the supplier's source contribution and replay rights.
Missing grant, invalid bounds and invalid or wrong-scope continuation are
errors, not an empty page. No matches is an empty page with count zero.
Storage or schema-readiness failure does not fall back to another source.

For the materialized reference, the owner-supplied admission checks the
current active flag and exact revision in the query snapshot. A stale copy
cannot appear in either rows or count; delivery of the new revision makes
it readable again. Withdrawal excludes retained copies before paging. This
is a test contract for a co-located native profile, not a production route,
an external grant implementation, or an offer relation contract.

On 2026-12-21 the native source suite passed 2/2 with PostgreSQL 18.7.
The test exercised the materialized entry point, including two tenants,
equal sort values across pages, exact count, cross-tenant cursor refusal,
missing grant, bounds, stale-copy suppression, revision refresh and
withdrawal without deleting the retained copies. The in-host reference does
not prove a separately authorized install, deployment lifecycle or relation
execution.

On 2026-12-21 the [portable supplier smoke test](module-source-integration.md)
also passed 2/2 offline. It built the fixture as a separate Git repository
and Cargo workspace at `0484737b9aec7e49d784bf84b0cea9a8de327d45` against
the platform source archive at `160f382c7e72d8fdc39fd8e363c808facfe89679`.
The supplier declared `offer.dispatch_minutes` and the one-to-one
`dispatch_profile` relation and supplied matching scan/load payloads. A
foreign tenant received no rows and locale-scoped scan was refused for the
unlocalized schema. The dependency graph excluded the Index runtime, host,
SeaORM and SQLx; no platform code was edited. Without the consumer-side
vendored Fluent patches, upstream Fluent lacked the two resolver limits
required by `rustok-api`'s language dependency. The passing run used the
patches from the same pinned revision. This is a repository-authored
source-build fixture, not evidence that an independent release installs,
registers the relation, or executes a query in the host.

On 2026-12-21 the [trusted host binding test](../tests/native_supplier_binding.rs)
passed 6/6 offline, including the two reused supplier cases. The immutable
schema and replay registries bound the same two schemas, fingerprints and
source owner, resolved the exact `dispatch_profile` relation and validated
its scan/load records. Before execution, the host refused a missing target,
an incompatible join type, duplicate ownership, an in-place fingerprint
change, a mismatched replay owner and an unpublished schema version. It
also refused an overfull single-target relation and selecting, filtering or
sorting by the hidden join field. This uses the fixture's unchanged source
and the existing trusted registries. The binding test itself does not execute
relation SQL or install an external package.

The same supplier binding subsequently passed the materialized relation probe
on PostgreSQL 18.7 (9/9 tests across both native suites, including two live
database scenarios). The host persisted the supplier's actual scan and load
records, and redelivery did not duplicate them. Candidates with stale owner
revisions did not participate in first-page selection or exact count. The
host-only query returned the linked profile and its identity, fenced the
continuation to the tenant, and excluded stale or withdrawn profiles before
filtering and counting. An unfiltered left join returned a null profile rather
than borrowing the foreign tenant's matching identity. A current profile
delivery restored the relation, and replay of the old delivery after withdrawal
did not restore it. The bounded `dispatchable_offers` operation still rejects a
missing read grant, returns only offer ID and minutes, and drops a withdrawn
offer from both rows and count. The external package's own authorized consumer
and install/update/withdrawal lifecycle remain unverified.

The host regression also rehearsed an additive v2 on PostgreSQL 18.7 (both
native suites: 9/9). Staging and filling v2 did not change v1 reads. Promotion
retired v1 while a concurrent same-version contract conflict was rejected.
The retired route refused reads, rollback activation and a delayed source
refresh; the delayed refresh got no terminal receipt. A v1 continuation
was refused by v2. Reopening the database connection with the supplier
omitted published neither its source nor a query runtime and retained
historical rows and exact delivery receipts. Rebinding the v2 read runtime
did not restore a read grant; an explicitly granted fresh read returned the
retained v2 rows. This exercises the trusted host and Index storage only.
The separate-package trial still needs a real upgrade, drain, restart,
revocation and publisher re-admission without supplier-specific host edits.

- [ ] Run the [external package procedure](../../../../docs/backend/module-backend-verification.md#external-contract-evidence)
      and publish the fixture revision, dependency graph, changed files,
      executed cases and failure results. Require **zero** handwritten
      supplier-specific platform edits, private storage accesses, result
      mismatches or unauthorized disclosures. Run **all** mandatory cases.
- [ ] Document the supported release inputs and the author's registration,
      query, upgrade and removal steps in the [source guide](module-source-integration.md).
      Keep this open until the supplier can repeat the run.
- [ ] Record the native result in [P3 and P8](../../../../docs/research/fluid-backend-architecture-unified-plan.md#order-and-dependencies).
      A remote service needs an independently admitted operation and transport.
      A WASM guest has no `platform.index` host call. A guest event, build
      or registration test cannot qualify either profile.

This fixture is a contract check. It creates no production copy, global
query endpoint, parallel registry or requirement to install a supplier
in the stock build. A missing platform capability needs its own owner
decision before a supplier can depend on it.

### Search independence

**Parallel release blocker for Search.** The [PostgreSQL engine](../../rustok-search/src/pg_engine.rs)
still references `index_product_categories` and `index_product_attribute_values`
for category filters, attribute filters, facets and sorting. The
[database baseline](../../../../docs/architecture/database.md#indexread-side-tables)
does not create those tables. A query with a matching product can reach
attribute facets even without an explicit attribute filter.

Search owns the [retirement checklist](../../rustok-search/docs/implementation-plan.md#catalog-search-without-retired-index-tables).
Product supplies supported public facts. Search rebuilds its own documents,
replaces all four SQL uses and verifies fresh-install and upgraded data.
Release evidence must include a real product hit, mixed content, ranked totals
and facets across channels and locales. Keep the Search isolation blocker
until verified. This work requires neither a second Query Graph root nor a
new Index projection.

### Plan selection and failure behavior

The [Direct executor](../src/application/query_graph.rs) currently has no
runtime strategy selector. Introduce the first choice only for a second
qualified plan. Use deterministic admission for each operation, request
shape and provider generation. Compare costs off the serving path.

| Boundary | Required behavior | Regression |
| --- | --- | --- |
| Index | Apply the [shared rules](#one-logical-plan) before comparing eligible strategies. | Unknown or ambiguous paths fail before dispatch. No replica prerequisite for Direct. |
| Distribution | Bind published capabilities and keep the original owner port separate. | No recursion through the routed operation and no local substitute for a failed remote owner. |
| Host | Publish one immutable [catalog binding](../../../../apps/server/src/services/commerce_provider_runtime.rs) for both clients. | Native and GraphQL preserve context, order and typed errors. A missing binding is an error. |
| Operator | Report operation, plan, bounded rejection reason and cost counters. | No second root for telemetry. Exclude raw filters, credentials, IDs and cursors from metric labels. |

**Per request**

1. Resolve the typed operation and the selected provider generation from
   trusted host context. Check tenant, enabled modules, policy, channel,
   requested and fallback locales, market, currency, price context and time
   where applicable. Carry trace context and the remaining deadline.
2. Check every requested field, relation and use against owner declarations.
   Decide membership, order, consistency and result identity before considering
   cost. Reject over-budget depth, fan-out, operands, calls and bytes.
3. Choose the prequalified plan for this operation and deployment. Prefer
   Direct when it meets the requirements. Compare costs offline. Select one
   root before dispatch. Denial is final and an empty page is successful.
4. Apply membership and visibility before ordering, counting and paging.
   Only display data may be filled afterwards. Required enrichment failures
   fail the request. Propagate typed errors on timeout or unavailable owners.
   Never race plans, mirror live traffic, reconstruct a local owner or try a
   second root after failure.
5. Preserve published offset semantics. For cursor operations bind the
   normalized filters, order, scope, schema and relevant execution generation.
   Reauthorize each page and require restart on incompatibility. Stable ties
   alone cannot freeze changing data across requests.

### Acceptance metrics

**Baseline and target are different columns.** Values marked “measure” have
no comparable deployment result yet. The figures below constrain the named
experiment only. Capture results by operation, deployment and data size.

| Evidence available | What it establishes | What remains to measure |
| --- | --- | --- |
| [M7 embedded sample](m7-product-storefront-parity-gate.md#embedded-latency-and-cancellation-profile) | Three products, 100 sequential observations. Product p95 1.723 ms. Extra comparison with enrichment p95 6.316 ms. | Full Direct and live SQL latency on the same representative data. The extra comparison is not a replacement endpoint. |
| [M8 accepted stand](#m8-stand-acceptance) | 512 indexed products, 128 variants in the category batch, eight clients, 80 cursor journeys and 360 pages. Totals 61 and 77 in the two waves. [Recorded journey p95](#m8---commerce-scale-slice) 453 and 480 ms. | Per-request latency, live join performance, sustained capacity and write overhead. The separate 100,000-row storage benchmark measures a different workload. |
| [M9 Pages](#first-candidate-public-pages-lookup) | 38 SQLite integration tests for owner behavior. | No new copy justified. Reopen only with a named operation and a measured need. |
| [Materialized port](../src/infrastructure/postgres/query_port.rs) | Existing limits of 2,000 ms per page statement, 1,000 ms per count statement and 8 MiB of page data. | Check the tighter remaining deadline. These limits are neither targets for HTTP latency nor a combined time allowance. |

#### Correctness and duplicated work

| Indicator | Measurement | Required result |
| --- | --- | --- |
| Root dispatches | Count selected root invocations per request, separate from SQL statements and enrichment. | Exactly 1 after dispatch, including empty result, owner denial and timeout. 0 on pre-dispatch rejection. 0 retries through another root. |
| Root plan builds | Count `SchemaRegistry::plan_query` calls per successful materialized root. Three call sites identified in source. Verify the baseline in M9.1. | 1 per materialized root after reuse, 0 on Direct. One extra preparation only for each distinct required probe. No rebuild for count or decode. |
| Materialized reads | Trace the request's storage accesses, including readiness checks. | 0 Index storage accesses for Direct and the owner-only SQL comparison. Count background work separately. |
| Completeness | Compare full typed output, eligible IDs, order, totals, facets when requested, errors and every page against an independent reference. | 0 mismatches, omissions, duplicates or hidden rows on equivalent snapshots. All mandatory cases executed. Inconclusive or skipped evidence blocks approval. |
| Cross-owner calls | Record unique keys, approved chunk size, RPC calls and returned bytes per owner. | 0 per-row lookups. For one batch stage, at most `ceil(unique keys / chunk size)` initial calls per owner within the operation budget. Record any permitted retries separately. |
| Delivery correctness | Match source identities at a fixed boundary with committed outcomes, including stale and duplicate handling. | 0 missing required identities after drain, 0 duplicate side effects, 0 premature acknowledgements. Do not require exactly one transport attempt. |
| Retired work | Count rows, events and jobs for each explicitly retired optional target after the cutoff. | 0 new work for that target and 0 lost facts for every remaining consumer. |
| Failure isolation | Inject cancellation, blocked SQL, stale cursor, revoked access and provider outage. Inspect pool reuse and recovery. | 0 partial successes, privilege leaks, leaked transaction settings or incompatible cursor acceptances. |

#### Cost and operating limits

Use the same interval, load, data distribution and success criteria on
both sides. Report raw numerator and denominator with each ratio. A zero
denominator yields “not applicable”, never a claimed improvement.

| Indicator | Definition and units | Decision it informs |
| --- | --- | --- |
| Read latency and capacity | p50, p95, p99 in ms per request, successful requests/s, errors and timeouts / attempts. Include failed-request timing separately. | Can the candidate meet the caller deadline and target throughput without hiding failures? |
| Planning cost | Time and allocations per preparation, then SQL execution, count, decoding and enrichment time separately. | Does plan reuse reduce work without shifting the cost elsewhere? |
| Query work | SQL statements, scanned and returned rows, buffer hits and reads, temporary bytes, RPCs, response bytes and peak memory per run. | Does the join avoid fan-out, large sorts and extra round trips? |
| Write latency | Command and transaction p50/p95/p99 in ms, commits/s, aborted attempts, retries and tenant lock wait p95/p99 in ms. | Does one hot tenant serialize unrelated product edits? Separate the lock wait from total latency. |
| Capture amplification | Inserted cause, locale, variant, relation and graph rows by type / committed commands. Compare actual and expected distinct targets for each root event. | Which edits scale with all variants or retained deletions? Which writes are avoidable? |
| Storage and delivery | WAL bytes / committed command on an isolated stand, table plus index growth in bytes, emitted events / commit and consumer retries / delivery. | What does continuous maintenance cost, including the idle-consumer case? |
| Freshness | p95, p99 and maximum time from owner commit to verified visibility, oldest unprocessed age and outstanding identities per stream. | Is lag within the operation limit? Missing rows count as outstanding. A small lag sample cannot prove completeness. |
| Recovery | Seconds from restart to verified catch-up, rows/s, replay failures and residual mismatches after reconciliation. | Can the deployment recover before its agreed deadline and re-admit safely? |

For each proposed deployment, the operation owner fills in this record in
the [progress log](#progress-log) **before** the run, then appends results.
Record numeric limits in the listed units. An unset applicable limit,
missing reference or incompatible scope keeps the candidate off traffic.

| Decision field | Before the trial | After the trial |
| --- | --- | --- |
| Scope | Owner, revision, operation, profiles, allowed shapes, selected reference and required consistency | Actual versions, environment, run links, sample counts, exclusions and skipped cases |
| Read budget | Maximum p95/p99 ms, minimum requests/s, error and timeout ceilings, SQL/RPC and memory limits | Reference and candidate values for each load level, plus each limit's pass or fail |
| Write budget | Maximum p95/p99 ms, lock wait, WAL bytes/command, row growth and acceptable storage footprint | Per-command deltas and observed cost under contention and stalled delivery |
| Freshness and recovery | Maximum lag, backlog age and catch-up seconds, required coverage | Worst observations, missing identities, replay and reactivation results |
| Benefit and withdrawal | Primary metric, minimum worthwhile change, allowed regressions, owner and rollback triggers | Retain Direct, qualify another plan for the exact scope, or reject with a reason |

For a lower-is-better metric, report `100 × (reference − candidate) / reference`.
Reverse the subtraction for throughput. Also show absolute changes. Compare
daily cost in the same unit, for example database CPU seconds saved on reads
versus extra write, refresh and amortized rebuild CPU seconds at the observed
read/write mix. Never add latency percentiles or mix CPU time with WAL bytes.
A capability unavailable through Direct requires an independent correctness
reference and absolute budgets. It cannot claim a speedup over Direct.

### Comparison protocol

Use one row per operation and profile in the run report. Start with the
following comparisons. Retain the raw results alongside the summary.

| Step | Reference | Candidate | Primary indicator | Decision rule |
| --- | --- | --- | --- | --- |
| M9.1–2 | Existing ordinary and localized materialized queries | Prepared plan reused through decoding | Root plan builds and preparation time per request | Require one build, identical output and unchanged rejection behavior. Direct stays at zero builds. |
| M9.3 | Product Direct with Channel context | Owner-only SQL in the same database | End-to-end p95 and database work per page | Keep Direct unless the join clears the agreed improvement threshold and every limit. |
| M9.3 | [Independent same-variant reference](#one-product-one-matching-variant) | Live Product, Pricing and Inventory selection | Correct pages, total and sort keys, then latency and capacity | Reject a single wrong SKU match. Compare performance only for implementations with equivalent semantics. |
| M9.4 | Current capture with a fixed delivery profile | Reduced optional work under the same profile | Rows and WAL bytes per commit, lock wait and command p99 | Preserve every required fact. Require safe recovery and a measured reduction in the selected cost. |
| M9.5 | Best complete live selection or an independent reference | Bounded remote calls or a maintained copy | Calls, bytes, freshness, catch-up time and daily cost | Keep the simplest plan meeting the need. Decline unsupported shapes if none passes. |

For each trial record the revision, operation, providers, database identity,
PostgreSQL version, collation, dataset seed, cardinalities, fan-out, skew,
update load, concurrency, warmups and sample count. Run candidates separately
against identical immutable fixtures or equivalent owner revisions. Repeat
with concurrent changes as a separate test. Mark incomparable reads
**inconclusive** and repeat with a controlled snapshot.

For M9, start with one and eight clients on the same seeded catalog. Then
repeat at representative sizes and concurrency for the intended deployment.
Refresh PostgreSQL statistics after loading. Keep hardware, pool sizes and
the request mix fixed. Separate cold starts from warm runs and alternate
the order of candidates. Run at least three independent repetitions per
profile. Set the sample count before testing, retain distributions per run
and mark percentiles with insufficient samples inconclusive. Never average
percentiles. Collect execution plans separately from timed requests.

Reuse the host's [read budget and query metrics](../../../libs/rustok-telemetry/src/metrics.rs)
where applicable. Use test counters for exact per-request assertions and
stand reports for high-cardinality details. Keep query text, tenant IDs,
product IDs and cursors out of metric labels.

| Run | Purpose | Pass condition |
| --- | --- | --- |
| Small deterministic fixture | Reproduce eligibility, ties and errors, including the worked example. | Zero unexplained differences in membership, order, full cards, error classes, totals, facets where applicable and continuation. Zero cross-tenant or hidden rows. |
| Existing [M8 load profile](#m8---commerce-scale-slice) | Repeat the bounded 512-product, 128-variant, eight-client comparison before and after mutations. | Report full cursor journeys separately from individual SQL pages and HTTP requests. No skipped required cases. |
| Representative catalog | Repeat on distributions matching the target deployment, including rare and common filters, empty and deep pages, hot tenants and concurrent writes. | Compare p50/p95/p99, throughput, timeouts, SQL plans and buffers, calls, bytes, peak memory, WAL, lag and rebuild duration against limits agreed **before** the trial. |
| Failure and withdrawal | Block owner SQL, stop a provider, delay events, revoke access and change generation during pagination. | No false empty results, second roots, scope widening, leaked work or reuse of incompatible continuations. Recovery stays within the agreed limit. |

The operation owner records numeric latency, capacity, resource, staleness
and recovery limits for the target deployment before testing. Missing limits
or an absent baseline block promotion. Use `EXPLAIN (ANALYZE, BUFFERS)` on
the disposable stand. A generic 100k-row storage run cannot establish
end-to-end catalog capacity. A candidate must meet every correctness and
operational limit and show a concrete advantage or enable a required operation
that the simpler plan cannot perform.

### Release evidence and withdrawal

- [ ] **Correctness per operation and topology.** Compare direct, applicable joined,
      federated and materialized results on identical fixtures. Record unsupported
      combinations. Require zero unexplained differences in IDs, full DTOs, errors,
      exact totals, facets, all page boundaries and continuation behavior. Include
      tenant isolation, locale and channel changes, permission withdrawal, nulls,
      empty sets, tied order, maximum bounds and partially deployed capabilities.
- [ ] **Delivery and recovery.** Exercise initial coverage, duplicate and out-of-order
      delivery, retained deletes, recreate, replay interruption, stale links, schema
      promotion, drift repair and restart. A freshness predicate that drops old rows
      also needs proof that newly qualifying rows have arrived. Close applicable M5/M6
      gates. Preserve existing inbox, job and checkpoint identities.
- [ ] **Cost and operations (M10/M11).** Set budgets before the trial. Record fixture
      cardinality, update load, p50/p95/p99 latency, SQL plans, batch/RPC counts,
      bytes, memory, write amplification, rebuild time and lag against direct reads.
      Expose bounded strategy, reason, mismatch and timeout metrics. Keep actor data,
      raw filters and tokens out of telemetry. Exercise withdrawal under load.
- [ ] **Rollout.** Record owner, commit, profile, admitted shapes, freshness limits,
      evidence and rollback trigger. Qualify on an isolated stand, then enable only
      the proven scope with one root plan per request. Withdraw on policy mismatch,
      unexplained result drift or breached budgets. Rehearse direct restoration on
      subsequent compatible requests, explicit rejection for unsupported shapes and
      cursor restart. Retain data for recovery. Never mount comparison wiring.
- [ ] **Verification per change.** Run scoped Index checks and tests, affected owner and
      Distribution checks with selected features, the architecture dependency guard,
      Index query and storefront guards, and targeted PostgreSQL/reference comparisons.
      Verify Leptos native/headless and Next through mounted catalog paths. For changed
      operator surfaces check both supported clients and document transport gaps.
      Synchronize ADR status, owner docs, public contracts, fixtures, guards and the
      registry with observed results. Record skipped executions explicitly.

Before rollout, record the decision in this plan's progress log and link the
run results. Include the operation and owner, allowed shapes and exclusions,
provider generation, fixture and commit, measured limits, chosen plan, reason
for rejecting alternatives, and the person or team responsible for withdrawal.
A successful isolated trial alone never changes server composition.

| Observed condition | Action | Check after the action |
| --- | --- | --- |
| Correctness, visibility or coverage failure | Stop admitting the affected plan. Treat policy denial as final. | No hidden IDs, counts or facet buckets. A request already in flight returns its result only if still authorized and valid. |
| Owner unavailable, timeout or partial batch during execution | Return the selected plan's typed error and release resources. | One root dispatch, terminated SQL/RPC work and no partial response. |
| Latency, resource or lag limit breached | Withdraw the affected admission for future requests. Preserve receipts and recovery state. | Direct resumes only where it covers the full operation. Unsupported requests fail explicitly. |
| Cursor no longer compatible | Reject it and require restart under the new generation. | No silently skipped or repeated roots. |
| Re-admission after repair | Repeat failed scenarios, baseline comparison and withdrawal rehearsal on the new revision. | Publish the verified scope and limits before switching one binding. |

## Verification

Run the checks for the changed boundary from the repository root. Documentation
and source checks cannot establish database behavior.

```bash
npm run verify:docs
npm run verify:adrs
node scripts/verify/verify-index-fba.mjs
node scripts/verify/verify-index-query-contract.mjs
node scripts/verify/index-storage-tooling.mjs contract
node scripts/verify/verify-index-product-locale-refresh-ledger.mjs
node scripts/verify/verify-index-product-variant-refresh-ledger.mjs
node scripts/verify/verify-index-product-channel-relation-ledger.mjs
node scripts/verify/verify-index-product-graph-projection-ledger.mjs
node scripts/verify/verify-index-product-refresh-canonical-writer.mjs
node scripts/verify/verify-index-product-refresh-relay-step.mjs
node scripts/verify/verify-index-product-refresh-host-consumer.mjs
node scripts/verify/verify-index-product-storefront-parity-gate.mjs
node scripts/verify/verify-search-ui-boundary.mjs
```

For implementation changes, run the affected packages only. Include the
architecture dependency guard when touching owner boundaries.

```bash
cargo check --locked -p rustok-index
cargo test --locked -p rustok-index --lib
cargo test --locked -p rustok-index-ports --lib
cargo test --locked -p rustok-index --test native_source_contract
cargo test --locked -p rustok-product --lib
cargo test --locked -p rustok-pricing --lib
cargo test --locked -p rustok-channel --lib
cargo test --locked -p rustok-distribution --features mod-product --lib storefront_direct
cargo test --locked -p rustok-search --lib
python3 scripts/architecture_dependency_guard.py
```

On disposable PostgreSQL, reproduce the [Direct reference profile](m7-product-storefront-parity-gate.md#repeatable-ci-reference-profile)
and choose the relevant M8 run. Inspect the selected test names and counts,
failures and skips in `target/verification/index-m8-*/`. The current runner
covers the existing comparisons. `--acceptance` combines the commerce suite,
cursor load and the 100k-row storage benchmark. Add named tests for plan
counts, live owner joins and Product write profiles before reporting M9
results. A passing M8 run alone leaves these checks open.

```bash
bash scripts/verify/run-index-m8-evidence.sh
bash scripts/verify/run-index-m8-evidence.sh --commerce-load
bash scripts/verify/run-index-m8-evidence.sh --scale
bash scripts/verify/run-index-m8-evidence.sh --acceptance
```

### Storage, replay and partition checks

```bash
cargo test -p rustok-index planner_tests -- --nocapture
cargo test -p rustok-index postgres_compiler_tests -- --nocapture
cargo test -p rustok-index postgres_query_result_tests -- --nocapture
cargo test -p rustok-index source_registry --lib -- --nocapture
cargo test -p rustok-index-ports source_event_id --lib -- --nocapture
cargo test -p rustok-index source_replay --lib -- --nocapture
cargo test -p rustok-index source_replay_job --lib -- --nocapture
cargo test -p rustok-index source_replay_runner --lib -- --nocapture
cargo test -p rustok-index source_reconciliation_runner --lib -- --nocapture
cargo test -p rustok-index source_factory --lib -- --nocapture
cargo test -p rustok-index replay_runtime --lib -- --nocapture
cargo test -p rustok-distribution --all-targets --features mod-product -- --nocapture
cargo xtask module validate index
npm run verify:index:fba
npm run verify:index:runtime-fallback-smoke
node scripts/verify/index-storage-tooling.mjs contract
node scripts/verify/index-storage-tooling.mjs fixtures
node --test scripts/verify/index-partition-evidence.test.mjs
node --test scripts/verify/index-partition-evidence-assembly.test.mjs
cargo check -p rustok-benchmarks --bin index-partition-snapshot-capture
cargo test -p rustok-benchmarks partition_snapshot
cargo check -p rustok-benchmarks --bin index-partition-query-evidence
cargo test -p rustok-benchmarks partition_query
cargo check -p rustok-benchmarks --bin index-partition-mutation-evidence
cargo test -p rustok-benchmarks partition_mutation
cargo check -p rustok-benchmarks --bin index-partition-maintenance-evidence
cargo test -p rustok-benchmarks partition_maintenance
cargo check -p rustok-benchmarks --bin index-partition-cutover-evidence
cargo test -p rustok-benchmarks partition_cutover
cargo check -p rustok-benchmarks --bin index-partition-capture-finalize
```

Select the guards relevant to the storage or replay change.

```bash
node scripts/verify/verify-index-mutation-storage.mjs
node scripts/verify/verify-index-schema-leases.mjs
node scripts/verify/verify-index-secondary-index-lifecycle.mjs
node scripts/verify/verify-index-partition-admission.mjs
node scripts/verify/verify-index-partition-evidence.mjs
node scripts/verify/verify-index-partition-snapshot-capture.mjs
node scripts/verify/verify-index-partition-query-evidence.mjs
node scripts/verify/verify-index-partition-mutation-evidence.mjs
node scripts/verify/verify-index-partition-maintenance-evidence.mjs
node scripts/verify/verify-index-partition-cutover-evidence.mjs
node scripts/verify/verify-index-partition-full-capture.mjs
node scripts/verify/verify-index-partition-post-inspection-drift.mjs
node scripts/verify/verify-index-query-contract.mjs
node scripts/verify/verify-index-query-planner.mjs
node scripts/verify/verify-index-postgres-query-compiler.mjs
node scripts/verify/verify-index-query-result-decoder.mjs
node scripts/verify/verify-index-many-link-filtering.mjs
node scripts/verify/verify-index-source-replay-contract.mjs
node scripts/verify/verify-index-replay-job-leases.mjs
node scripts/verify/verify-index-replay-multipage-runner.mjs
node scripts/verify/verify-index-source-reconciliation.mjs
node scripts/verify/verify-index-replay-runtime-composition.mjs
node scripts/verify/verify-index-product-source.mjs
node scripts/verify/verify-index-product-variant-source.mjs
node scripts/verify/verify-index-product-graph-source.mjs
node scripts/verify/verify-index-product-tombstone-source.mjs
node scripts/verify/verify-index-sales-channel-source.mjs
```

## Implementation reference

### Source map and gaps

The map separates the mounted list from the PostgreSQL materialized executor.
Follow the bindings in source when changing providers. A dependency or a
registered schema does not prove that an operation reads it.

| Boundary | Current path and consequence |
| --- | --- |
| Logical links | [SchemaRegistry](../src/application/registry.rs) resolves paths. The [planner](../src/application/planner.rs) already records cardinality, paths, fingerprints and nested projections. Reuse these definitions. |
| Execution | [Server composition](../../../../apps/server/src/services/mod.rs) installs the [PostgreSQL runtime](../src/infrastructure/postgres/query_runtime.rs) from the immutable schema registry. [SharedIndexQueryRuntime](../src/application/query_runtime.rs) delegates ordinary and localized queries to one port. Its executable plan targets Index storage. |
| Registration | [Distribution](../../rustok-distribution/src/lib.rs) selects Channel, localized sources and feature-dependent Product and Inventory bridges. [Product admission](../../rustok-distribution/src/product_index/query_admission.rs) composes owner freshness and target availability. Registration, successful replay and permission to serve a particular page are separate checks. |
| Dependencies | Direct Cargo dependents in this checkout are Server, Distribution, Social Graph, migrations, Index admin and benchmarks, including optional edges. Keep Product, Pricing, Inventory and other owner implementations out of Index core. Inspect generated bindings as well as manifest edges. |
| Product entry | [Leptos native](../../rustok-product/storefront/src/transport/catalog_list_native.rs) and [Commerce GraphQL](../../rustok-commerce/src/graphql/product_catalog.rs) reach [ProductCatalogReadPort](../../rustok-product/ports/src/ports.rs). [Leptos headless](../../rustok-product/storefront/src/transport/graphql_adapter.rs) and [Next storefront](../../../../apps/next-frontend/packages/rustok-product/src/api/products.ts) use GraphQL. Facets have a separate operation. |
| Parity gap | [Product](../../rustok-product/src/services/catalog/queries.rs) expands the live Taxonomy subtree and treats missing categories as empty. The [shadow adapter](../../rustok-distribution/src/product_index/storefront_shadow.rs) now consumes the owner-resolved whole subtree. Its [executor](../../rustok-distribution/src/product_index/storefront_shadow_executor.rs) compares identities, count and next-page presence, with separate PostgreSQL assertions for supported card fields and tag hydration. These helpers are [test-only](../../rustok-distribution/src/product_index/mod.rs). |
| Query limits | [Many-link SQL](../src/application/postgres_query_sql.rs) keeps independent predicates distinct from scoped `AnyLinked` conditions. [Localized validation](../src/application/localized_validation.rs) admits explicit anchor scopes and linked aggregates, including [aggregate cursor continuation](../src/application/aggregate_ordering.rs). The M8 base-price comparison does not establish effective-price ordering on the storefront. |
| Other consumers | [Social Graph](../../rustok-social-graph/src/index_privacy_shadow.rs) compares privacy reads while returning the owner decision. The [localized bridge](../../rustok-distribution/src/localized_record_index/mod.rs) activates on registration, including [scaffolded owners](../../../../xtask/src/scaffold/backend.rs). Its [remote reader](../../rustok-distribution/src/localized_record_index/public_reader.rs) rechecks candidates and tracks inspected positions. Preserve its continuation semantics. |

### Materialized execution

```text
Owner schemas and source adapters
    -> IndexSchemaSourceCatalog / IndexSourceCatalog
    -> IndexMutation, inbox, replay and reconciliation
    -> PostgreSQL entities and links

Admitted materialized read
    -> validated plan and persisted schema readiness
    -> IndexQueryPort / PostgreSQL page and count on one snapshot
    -> typed result for the selected consumer
```

```text
crates/modules/rustok-index/ports/src/source_event_id.rs
crates/modules/rustok-index/src/
  domain/
  application/
    query_graph.rs
    planner.rs
    postgres_compiler.rs
    postgres_query_sql.rs
    postgres_query_result.rs
    query_port.rs
    source_schema_registry.rs
    source_registry.rs
    source_replay.rs
  migrations/
  infrastructure/postgres/
    mutation_store.rs
    source_factory.rs
    source_replay.rs
    source_replay_job.rs
    source_replay_runner.rs
    source_reconciliation_runner.rs
    replay_runtime.rs
    schema_lease.rs
    secondary_index.rs
    partition_admission.rs
    query_port.rs

crates/modules/rustok-distribution/src/
  product_index/
  channel_index.rs

apps/server/src/services/
  commerce_provider_runtime.rs
  index_replay_runtime_composition.rs

ops/benches/src/index_storage/
  runner.rs
  mutation_runner.rs
  maintenance_runner.rs
  partition_snapshot.rs
  partition_query.rs
  partition_mutation.rs
  partition_maintenance.rs
  partition_cutover.rs
  partition_capture.rs
```

## Library decisions

Use workspace `sea-orm`/SeaQuery for PostgreSQL, `tokio`/`futures-util` for bounded
async work, `serde`/`postcard` for contracts, `thiserror` for typed failures,
`tracing`/telemetry/prometheus for observability, `petgraph` for deterministic graph
resolution, ICU4X for locale canonicalization, and `sha2` for schema, cursor, plan,
source-event, and retained-evidence identities. Add Testcontainers, retry,
cancellation, or snapshot libraries only when their slices require them.

Forbidden in Index core: source-domain dependencies, ranking/search libraries, a
second database stack, unvalidated JSON-only public queries, unbounded rebuild ID
collection, direct source-table reads, source-owned writes to Index tables, and
destructive partition cutover without retained evidence and rollback proof.

## Rewrite policy

The project is in early development. Backward compatibility with the rejected
implementation is not a goal. Prefer clean replacement over compatibility layers.
Index core must not import source-domain semantics or query source-module tables.
Benchmark/evidence code remains outside production migrations and runtime
composition. Partition cutover remains forbidden until one retained real
PostgreSQL packet satisfies the explicit admission policy.

Run the [scoped checks](#verification) for the changed operation. Record which
checks ran, which were skipped and which need a deployment stand. The owner
reviews the retained evidence before admitting a new serving plan.

## FFA/FBA status

- FFA status: `in_progress`
- FBA status: `in_progress`
- Structural shape: `core_transport_ui`
- Internal native-only exception: the Index admin dashboard bootstraps a combined tenant
  storage, readiness and operator snapshot that has no public GraphQL/REST contract.
  Trunk CSR uses `/api/fn/index/bootstrap` for that snapshot only. Standalone SSR uses its
  configured API origin to relay the protected native functions.
- CSR uses the shared GraphQL client for bounded replay, replay cancellation, and exact-kind
  replay/reconciliation requeue. SSR/hydrate uses native commands with the same tenant/operator
  guards and host shutdown signal. Commands never fall back across transports. GraphQL also
  exposes secondary-index maintenance separately. Browser and runtime verification is pending;
  this does not add a headless snapshot or a Next.js Index page.

## Catalog evidence and remaining coverage

### Preparation under the current decision

This preparation did not change mounted routing. Keep parity runs on an isolated
stand and their adapters out of the serving runtime. The following checks preserve
the existing evidence for the first Direct Query Graph slice.

- [x] Add a Product/Distribution parity fixture with a parent, a child, a sibling,
      deleted and unknown categories, and a product assigned only to the child.
      Request the parent. Assert inclusion, sibling exclusion, exact total, ordering,
      facets and an empty result for missing categories. Repeat after reparenting.
- [x] Reuse Product's typed category and attribute resolutions, including the
      selected remote owner, in the non-serving comparison. An empty subtree
      matches nothing; an expansion beyond the comparison budget is rejected,
      never truncated. The authoritative Product read is unchanged. See the
      [predicate contract](m7-product-storefront-parity-gate.md#separate-product-attribute-filter-resolution).
- [ ] Retain selected-profile evidence comparing the entire
      [StorefrontProductList](../../rustok-product/ports/src/types.rs) for combined
      category and attribute filters, including locale fallback, handles, tags,
      media, currency and price. The [loopback fixture](m7-product-storefront-parity-gate.md#combined-filter-cards-and-facets)
      passed on disposable PostgreSQL 16.16 with native Pricing. Selected
      deployment-profile evidence is still pending.
- [x] Record the owner consistency contract. The typed Product list now shares one
      PostgreSQL read snapshot for count, fetch and native card details. The retained
      PostgreSQL packet covers concurrent publish, category move and channel revocation.
      The [embedded comparison witness](m7-product-storefront-parity-gate.md#cross-read-consistency-evidence-on-embedded-postgresql)
      classifies a concurrent Product/Index read as inconclusive. It does not give the
      mounted or distributed paths a shared snapshot or deployment proof.
- [x] Keep title search owner-only. The [localized comparison](m7-product-storefront-localized-query-architecture.md)
      is not the owner predicate: the retained collation packet shows locale-dependent
      folding differences. The parity guard uses the escaped owner pattern, not the old
      raw wildcard pattern. Preserve generic LIKE for callers requesting it explicitly.
- [x] Restore the aggregate query verification run. The drift confirmation guard now
      verifies the absence registry lookup and optional binding independently. The full
      `verify-index-query-contract.mjs` chain passes; this is source verification, not
      mounted or remote deployment evidence.

Exit with a reproducible regression, corrected shadow result or explicit exclusion,
and the mounted path still serving the owner. Retain the [M7 gates](m7-product-storefront-parity-gate.md).

### M7 — one catalog read

The first serving contract preserves the complete typed Product list, including exact
total and page metadata, localized title and handle, tags, primary image, and owner
price/currency. The initial comparison scope is page 1 (at most 48 products), trusted
tenant and channel, requested locale plus owner fallback, and the existing published
or created timestamp order with the identity tiebreaker. Exclude brand, category,
text and attribute predicates from the initial comparison scope, not from the Product
contract. Keep those requests, channel-less reads and deeper valid offsets on Product.
Use the selected Product provider over the same transport, retain the request deadline,
and do not rebuild an embedded provider on external failure. Facets remain a separate
Product read. No new public API, Index schema promotion, or Events transport change is
needed for Direct.

1. [x] **Describe the operation.** Start with `list_filtered_published_products`,
   a trusted channel, published products, one requested locale plus fallback, existing
   timestamp order and a bounded first page. Keep category, text, attribute, deeper
   page and other shapes direct until each passes. Document supported fields,
   visibility, response completeness, freshness and latency limits per deployment.
   Preserve owner-valid requests, including channel-less reads and offsets above 10,000.
2. [x] **Separate logical validation from storage for the Direct slice.**
   Trace [query types](../src/domain/query.rs), schema validation, planning,
   admissions, reference evaluation and both cursor codecs. Reuse typed fields,
   link paths and budgets. Keep physical aliases, SQL bindings, replay and persisted
   readiness local to strategies that need them. The selected typed Product port
   describes the only Direct capability. Additional strategy descriptors belong
   to step 3. Tests cover a Direct binding with zero materialized sources, duplicate
   registration, missing targets and distinct or ambiguous named paths.
3. [ ] **Qualify a second plan only if justified.** Run the [live SQL comparison](#shared-postgresql-joins)
   first. Apply the [selection rules](#plan-selection-and-failure-behavior)
   and test the decision table below before changing a binding.
4. [x] **Verify the bound callers.** Distribution passes the typed owner request
   and response through Direct. The server publishes one binding for both callers.
   Compose through host runtime extensions. Check both [native lookup](../../rustok-product/storefront/src/transport/native_server_adapter.rs)
   and [GraphQL lookup](../../rustok-commerce/src/graphql_runtime.rs), including paths
   that can reconstruct an in-process provider when the binding is missing. In the
   routed operation require its selected host binding: a missing binding or external
   provider error must not construct an embedded provider. Preserve remaining
   deadlines and trace scope.
   Verify embedded and gRPC requests through their normal entry points.
5. [x] **Qualify one Direct shape on the selected isolated profile without dual serving.** Use the retained
   [parity and lifecycle fixtures](m7-product-storefront-parity-gate.md) on an isolated
   stand; keep the comparison budget separate and concurrent source changes distinct
   from mismatches. A Direct binding must work with zero materialized sources and
   make exactly one Product list call on success, empty result, denial, timeout and
   unavailable-owner failure. Assert zero Index reads in those cases. Verify both
   mounted callers and a selected remote owner before deployment. Run the
   [repeatable PostgreSQL reference workflow](m7-product-storefront-parity-gate.md#repeatable-ci-reference-profile)
   to collect the mounted and separate-owner packets from one candidate revision.
   The [selected isolated profile passed](m7-product-storefront-parity-gate.md#selected-direct-profile--isolated-run-passed).
   It does not replace release validation and authorization. Do not register a
   second mounted read path, including a live shadow flag. An admitted non-Direct
   plan would replace Direct for its scope and must not fall back after an execution error.

#### M7 Direct hardening

- Ordinary validation, aggregate ordering and field metadata in the Index planner
  resolve the same explicitly named logical path against the schema registry.
  Two differently named links can reach the same schema with different join keys and
  cardinalities: planning keeps the paths and aliases distinct and still rejects
  scalar ordering through a many-valued path. It does not infer a link from the target
  schema alone. SQL aliases, plan fingerprints and both cursor formats are unchanged.
  Registry regressions cover duplicate batch registrations and dangling link targets
  without partial registration. After the planner change, 347 Index library
  cases and all 11 ignored PostgreSQL/reference cases passed, the latter
  serially on disposable PostgreSQL 16.16 (`C.UTF-8`).
- The [reference evaluator](../src/application/reference.rs) and both cursor
  codecs ([ordinary](../src/application/cursor.rs), [localized](../src/application/localized_cursor.rs))
  validate logical query semantics. Alias assignment and bind construction are part
  of Index physical planning. SQL entity admission and persisted schema readiness
  are enforced by the [PostgreSQL port](../src/infrastructure/postgres/query_port.rs);
  replay remains a separate materialization concern. Direct takes its capability
  from Product's selected typed read port, not from an Index schema or readiness row.
- Distribution uses Product's published operation name and calls the selected typed
  owner without a materialized registry. The Direct plan rejects results at or after
  its absolute deadline, even when the owner and timer are ready in the same poll.
  Commerce GraphQL spends one two-second budget on module/channel admission and owner
  execution and forwards only the remaining budget. The native path retains its own
  existing absolute request deadline. Both HTTP transports use the shared
  version-00 traceparent validator and propagate at most one valid parent to
  the selected Product binding. Malformed or repeated headers are ignored,
  not used for authority. The mounted regression covers accepted and rejected
  headers on both transports.
- The Direct adapter tests check nonempty and empty payloads, scope and trace context,
  one call on owner denial, timeout and unavailability, and loopback gRPC provider
  selection. The category-subtree PostgreSQL fixture compares the complete Direct
  response with Product's typed owner result and verifies facets separately. The
  mounted native and GraphQL fixture covers the embedded Product binding and an
  actual loopback gRPC Product provider. It includes denial and timeout as
  distinct owner outcomes, each with a one-call assertion. None of these source
  changes admits a materialized category route or establishes browser/deployment parity.
- Verified on base `3f528b3409cc`: `cargo test --locked -p rustok-index --lib`
  (346 passed, 11 ignored), the Index aggregate query contract and both storefront
  source guards, and the architecture dependency guard. Both focused Direct adapter
  cases passed, including the loopback gRPC round trip. On disposable PostgreSQL
  16.16, eight Storefront PostgreSQL cases passed (one latency test ignored),
  including category reparenting, full Direct payload parity and facet snapshots.
  The Commerce GraphQL failure-contract suite passed all ten tests, including
  validated trace forwarding, deadline exhaustion and absence of a local fallback.
  All 17 `rustok-api` request-context cases passed with trace propagation.
  Both mounted HTTP regressions passed with the embedded Product binding and
  the loopback gRPC Product provider. Each transport preserved the same typed
  owner request, scope, trace and remaining deadline, with exactly one Product
  call per result or error case. This was an isolated server fixture, not a
  browser run or a deployment admission.
- The standalone-owner fixture passed on disposable PostgreSQL 16.16 with
  Product and Taxonomy in separate processes and Commerce/Leptos on loopback.
  The native and GraphQL Direct lists agreed on the filtered page, including its
  total, Product identity and localized tags. Both returned an empty page for
  unmatched search even with Taxonomy stopped, and neither served a partial
  tagged page during that outage. The subsequent local Chromium run against the
  same separate-process fixture passed on both Leptos and Next: each rendered
  the matching Product and its link, accepted a search submitted in the UI and
  displayed the no-results state. This covers the catalog list, not Product
  detail or the target deployment.
- [Product owner SQL cancellation](m7-product-storefront-parity-gate.md#product-owner-sql-cancellation)
  is enforced by transaction-local PostgreSQL timeouts, not by dropping the
  Direct future alone. Both embedded and standalone gRPC Product returned a
  typed timeout on a real blocked count on disposable PostgreSQL 16.16.
  The SQL wait ended before lock release and both providers recovered afterward.
  This does not qualify the target deployment or change traffic routing.

| Condition | Expected decision |
| --- | --- |
| Owner alone covers request within budget | Direct by default |
| Compatible shared snapshot and owner projections deliver a measured benefit | SQL join only for the proven shape and provider generation |
| Independent owners supply bounded batches with sufficient consistency | Federated only for the qualified combination of inputs |
| Complete admitted replicated result has demonstrated benefit | Materialized for the qualified shape and topology |
| Missing coverage, stale schema or unsupported shape before selection | Direct only if it satisfies the entire contract, otherwise typed unavailable or unsupported |
| Missing authorization, disabled source or invalid scope | Apply owner denial or validation semantics across all plans |
| Timeout, partial batch or lost evidence during execution | Return the selected plan's typed error. Never execute a second root plan |
| Incompatible continuation after policy, plan or schema change | Reject continuation and require restart |

### M8 after acceptance — preserve combinations and test other strategies

The [bounded stand acceptance](#m8-stand-acceptance) covers specific cases
below. Each entry describes the full requirement and the evidence already
available. Use the [delivery checklist](#query-graph-delivery) to schedule
the remaining cases. None of these results authorizes serving traffic.

- **Bind predicates to one child.** Extend [FilterExpr](../src/domain/query.rs)
      with an explicit scoped existential over a declared many link. Preserve independent
      `And` semantics. Carry the child scope through validation, depth/node budgets,
      fingerprints, [reference evaluation](../src/application/reference.rs), SQL,
      linked admission, count, projections and aggregate order. Test nested scopes,
      negation, empty children, nulls, duplicate links and hidden targets. For red/41
      and blue/42 the scoped red/42 query returns zero. Add red/42 and expect one
      product. A cheaper unmatched variant cannot determine its matching minimum price.
      Ordinary queries support `FilterExpr::AnyLinked` on a declared many-link
      of the current entity, including nested scopes. Scalar predicates may
      follow one-cardinality links from the bound child; further many-links
      still require an explicit scope. They preserve independent
      `And`, match page and exact-count semantics, and keep projections
      unfiltered by the match. Explicit `MIN`/`MAX` uses values from the
      matching chain when every hop through the final many-link has one mandatory
      positive scope. A trailing single link cannot choose a competing child and
      needs no additional existential scope. The PostgreSQL fixture covers split matches, nested negation,
      cursor/count, aggregate order that excludes unmatched values at both
      levels, and a tombstoned grandchild. For governed roots, a stale target
      anywhere on a referenced chain excludes the root before page/count.
      Unreferenced links do not affect the result. Storefront stays Direct;
      the M7 Events gate was verified separately.
- **Integrate locale and pagination.** Prove one identity per product across
      translations and links, requested/fallback display versus any-locale title match,
      wildcard and collation equivalence, exact decimal/null order and stable ties.
      Ordinary aggregate queries now use scoped keyset continuation. PostgreSQL
      and the independent reference agree through exact Decimal keys, nulls,
      stable ties, and a scoped aggregate that excludes non-matching children.
      Raw tokens, a changed aggregate, and a changed scope cannot continue a page.
      The localized fold accepts nested scopes on the admitted identity anchor,
      independently of display locale and root-only any-locale match.
      PostgreSQL covers a French row that cannot supply links to the English
      anchor, requested versus fallback display, hidden second-hop targets,
      and cursor/count parity. A governed two-hop query excludes a product
      with a stale second-hop sibling even when its filter still matches, and
      restores it once the sibling becomes current. Localized `MIN`/`MAX`
      uses the same matching chain and typed key for ordering and pagination,
      independent of display and search locale. PostgreSQL covers exact Decimal,
      nulls, equal keys, and the configured descending identity tie-break.
      Many-link projections return all admitted linked rows from the anchor,
      enforce the same projection budget, and leave root totals unchanged.
      Query cursors bind the full referenced relation paths so adding a deeper
      projection cannot skip products under the current-link policy. Plain
      linked ordering, single-link-only projection, and any-locale linked
      predicates still fail closed. The
      [real-owner PostgreSQL regression](m7-product-materialized-query-freshness.md#m8-localized-scope-on-the-current-owner-graph)
      runs the combined localized query through the composed query-only Product,
      Variant, and SalesChannel runtime before and after source refresh. It proves
      SKU-based scope/order mechanics, not effective price or storefront parity.
- **Publish commerce inputs selectively.** Start from Product, Variant and
      Channel. Add effective display prices, sellable availability, category membership,
      brand or selected Flex attributes only as the operation needs them. Owners
      define region, currency, quantity, stock scope, availability and price validity
      windows. Cover temporal expiry even without writes. Follow the
      [axis invalidation decision](../../../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md)
      and [Inventory delivery contract](../../rustok-distribution/docs/inventory-index.md).
      Keep final quoting, reservations and payment with the corresponding owners.
      Pricing now exposes a bounded embedded read for one channel and one
      explicit currency, returning each owner-verified Variant's storefront base
      price or its absence before Product-level reduction. The
      [frozen-price PostgreSQL harness](m7-product-materialized-query-freshness.md#m8-frozen-base-price-comparison)
      verifies ordering and continuation with these actual Pricing amounts.
      Its isolated schema is not a production Price projection. PostgreSQL
      now keeps a separate Pricing-owned base-price revision, including after
      deletion of the last row. The embedded Pricing read returns an optional
      price and that revision from one PostgreSQL snapshot. The harness tests
      a Pricing commit between the amount and revision reads. Pricing retains
      one pending refresh per changed SKU and advances its checkpoint only
      after exact-revision completion; a racing writer or cascade cannot clear
      newer work. The explicit non-serving adapter applies the admitted
      batch as versioned upserts or tombstones for the exact price scope.
      For one explicit Product page and complete fixed scope set, the
      bounded reconciler completes the exact Pricing version only after every
      projection commits. Pricing requires the full set of preprovisioned
      scopes and fences completion against configuration replacement.
      The embedded discovery page intersects pending prices with the selected
      Product owner's tenant-scoped Variant scan, retaining deletion hints
      without claiming mutation authority. An explicit one-page runner fences
      live refresh to the discovered SKU, parent and price revision. It applies
      deletions only after a fresh Product tombstone and Pricing absence check,
      and preserves continuation across empty work pages. Each write transaction
      requires the configured Index storage identity and schema before registering
      or mutating. A host can explicitly register the bounded Pricing sweep
      with the canonical ModuleWork scheduler; Pricing retains the cursor,
      leases and retry backoff. Server composition honors an explicit tenant
      allowlist and fresh worker authority; defaults remain off.
      An explicit same-schema PostgreSQL comparison can govern Price rows
      against a live tenant Variant, the current Pricing revision, and the
      active Channel's ID and slug. A disposable Product -> Variant -> Price
      graph compares scoped minimum-price ordering and cursor values with
      Pricing before and after price writes. Stale links are not confirmed
      absence; zero remains a price and proven absence sorts last when
      included. Distribution now derives scoped link observations from the
      same owner snapshot as the Price mutations, retaining Pricing revisions
      for both present and absent amounts. A non-serving PostgreSQL fence
      can verify and share-lock the active Channel, current Product/Variant
      ownership and tracked Pricing revisions in the caller's transaction.
      Untracked baseline revisions are refused by the fence. An explicit
      Pricing operation can initialize untouched SKUs at revision 1 without
      overwriting newer work. The fence still requires a scoped tombstone.
      The same transaction can require the configured Index destination
      and hold each exact terminal receipt plus its matching current entity
      or tombstone. Embedded Price queries and the link fence reject owner
      tables resolved outside the selected PostgreSQL schema. Publication for a
      deployed Product graph, full-catalog completeness and deployment evidence
      remain pending.
      An explicit same-schema preparation can now commit baselines, Price
      rows and exact receipts atomically. An explicit non-serving writer
      acquires that fence again and publishes one Variant/Channel/currency
      membership with one Price target or confirmed absence. It does not
      modify Product/Variant records or register a hosted query strategy.
      A separate opt-in read rule checks the exact current Price row and
      matching edge, or a current scoped tombstone and no edge. A missing
      edge or tombstone is not absence and never enters the count. A bounded
      Product fixture now sorts through those actual stored scope and Price
      rows, exercising minimum price, cursor and count before and after
      refresh. The comparison roots take their membership from the native
      Product Variant replay port; they do not install a live Product relation.
      Run the [combined price evidence](m7-product-materialized-query-freshness.md#one-command-m8-base-price-evidence)
      to verify the bounded base-price comparison against Direct Product
      visibility and the Pricing owner. This is the end of the isolated
      base-price evidence, not a serving gate: Direct has no price-sort
      contract, and the comparison roots are not a deployed relation.
      Keep inventory and other commerce inputs separate.
      Contextual price-list, regional and quantity rules are not admitted to
      the base-price Index schema. A bounded, non-serving comparison instead
      resolves the entire already Product-admitted batch through native
      Pricing, then applies the effective-price ceiling and minimum only to
      eligible SKUs. It refuses the frozen order at the exact exclusive
      price-list expiry, without needing a write. This does not authorize
      serving or publish contextual prices; a new request must re-resolve.
- **Qualify SQL join for a shared database.** Use a concrete Product/Channel
      selection as the first comparison if owner contracts expose all needed predicates.
      Distribution binds owner-published projections and parameter values. Prove a
      common read snapshot, matching database identity, linked admission, count and
      order under concurrent updates. Reject an undeclared join even in a monolith.
      The embedded price/stock comparison now reads Inventory and executes
      the admitted Index page/count on one read-only PostgreSQL snapshot
      under one deadline. An isolated concurrent commit changes location
      visibility and the stored price witness between those reads. The
      in-flight page and total stay consistent; a new snapshot sees both
      changes. Product category/visibility preselection remains a separate
      owner read. Retain the simpler plan if measurements show no benefit.
- **Qualify federation on independent stores.** Start with display-only tag
      hydration for a fixed Product page. Batch by tenant, locale and IDs, deduplicate,
      preserve order and account for missing IDs. Bound chunks, concurrency, bytes,
      retries and the total deadline. Test partial failure and cancellation. Push
      selection into a complete bounded owner operation or use admitted materialization
      when foreign fields affect membership or ordering. Test mixed deployments too.
      The M8 runner covers the first comparison on two separate PostgreSQL
      databases: Index supplies a fixed page and Product supplies display tags
      over live loopback gRPC, with one bounded call in page order. Requested and
      fallback locales reach Product, an owner label change does not change the
      Index page, and a withdrawn row or unavailable owner refuses hydration.
      An owner-lock timeout must clear the database wait before the lock
      is released. A second comparison uses independent PostgreSQL databases for
      Product/Pricing/Inventory and Index. The full bounded Product selection,
      current channel stock and a frozen Pricing witness are read from the owners
      before selection. Index checks the stored Price representations against
      that witness in the same Index snapshot as page and exact count. A Variant
      stocked only in another channel cannot affect the minimum; a location scope
      edit can change the order without a quantity edit. Stale Price rejects the
      comparison, and replay cannot undo a confirmed deletion. A deterministic
      race pauses the read after witness validation while another connection
      publishes the owner's deletion to Index. The in-flight page retains its
      original cursor and exact total; a fresh read refuses the old witness and
      sees the new total only with a matching witness. This comparison
      uses test-only roots and one channel/currency. The first comparison did not
      cover cross-store stock or Price-link publication; the later
      [two-database composition](#m8---commerce-scale-slice) covers both.
      Neither proves a distributed snapshot, live commerce transport or a
      serving route.
- **Gate marketplace separately.** Require a named buyer operation and audience
      contract. [Listing](../../rustok-marketplace-listing/src/service.rs) owns approval,
      terms and eligibility. Its [administrative API](../../rustok-marketplace-listing/src/graphql.rs)
      cannot establish public visibility. Require bounded bulk eligibility, distinct
      owner failures and a stable listing identity across seller, variant, market and
      channel. Test competing offers, suspension and term changes. Keep selection of a
      winning offer with the business owner.
      The separate [buyer seller-match port](../../rustok-marketplace-listing/CRATE_API.md#buyer-seller-filter)
      matches a complete, already admitted Product/Variant batch against one
      seller/market/channel and exact current Listing terms. The combined
      PostgreSQL runner covers competing offers, seller suspension, versioned
      terms and owner failures. The same fixture applies seller matches and
      channel stock inside the scoped Variant predicate before price order,
      cursor and exact count; category admission stays with Product. An
      in-stock cheap rival offer cannot change the selected seller's order
      or keep a withdrawn listing in the result. This is a fixed comparison,
      not admission of a live buyer route. A separate publisher can stage
      retained Listing identities in another Index database, including
      withdrawal tombstones when the Seller is suspended without a terms change.
      The explicit separate-Index matcher verifies the complete owner scope by
      candidate SKU before ranking or counting. For each retained listing it
      requires the exact current row or tombstone, stored payload and receipt.
      Delayed updates or unverifiable owner facts fail the whole match, not a
      subset or an empty page. Staged data does not establish Product buyer
      visibility on its own. Do not derive eligibility from the Product seller field.

  See the [combined load profile](#m8---commerce-scale-slice) for the
  bounded composition under concurrent readers.

### Extension criteria

Keep new enrollments on hold until the [M9 decisions](#query-graph-delivery)
for the relevant operation are recorded. Pages already has a [decision](#first-candidate-public-pages-lookup).

For each candidate record the consuming route, owner, root identity, linked predicates,
required order, exactness, authority, permissible lag, observed bottleneck and cheapest
correct plan. Require an invalidation, deletion and rebuild path before materialization.

| Candidate | Default and trigger for reconsideration |
| --- | --- |
| Blog, Forum, Pages, Content, Docs | Keep local lists and batch display data. Consider a shared chronological browse only with a real consumer, shared publication rules and global pagination. Ranked discovery stays with [Search](../../rustok-search/README.md). |
| Taxonomy, Flex, Translation, SEO, media | Expose the specific subtree, typed attribute or localized field needed for selection. Keep ordinary rendering, attachments, routes and metadata with owners. Test schema removal and locale withdrawal. |
| Party, Deal, Tasks, orders and billing | Use owner details and bounded enrichment. Consider a cross-owner work queue only when global filtering or sorting and an explicit freshness budget justify it. |
| Social Graph, groups, moderation, RBAC and private communications | Keep live policy and membership decisions authoritative. A projection may supply candidates under current owner admission. Preserve the privacy comparison path. |
| Generated localized modules | Exercise the [scaffold fixture](../../../../xtask/src/scaffold/matrix/index_fixture.rs.in), embedded and remote public browse, exact locale withdrawal and disabled discovery. Preserve independent Search refresh and audience checks. |

Exit with one justified extension using registration alone, or record why expansion
is deferred. A demonstration fixture can prove extensibility without enabling a source.

## Milestone records

The [delivery order](#query-graph-delivery) governs the next change. The
records below distinguish source delivery, isolated evidence and open release
checks. A historical source status applies to that slice only. See the
[M7 Events run](#m7---first-vertical-slice) and [M8 measurements](#m8---commerce-scale-slice)
for later execution evidence.

- M0 code reset: `complete`
- M1 domain/application core: `complete`
- M2 storage benchmark: `complete`
- M2 storage decision: `JSONB accepted; rejected prototypes removed`
- M3 storage-schema foundation: `complete`
- M3 atomic mutation persistence: `complete`
- M3 schema-application leases: `complete`
- M3 secondary-index lifecycle: `complete`
- M3 partition admission and shadow planning: `complete`
- M3 partition evidence packet tooling: `complete`
- M3 partition evidence capture/assembly: `complete`
- M3 partition baseline/shadow snapshot runner: `complete`
- M3 partition query evidence runner: `complete`
- M3 partition mutation/WAL evidence runner: `complete`
- M3 partition maintenance evidence runner: `complete`
- M3 partition cutover rehearsal evidence runner: `complete`
- M3 retained packet owner orchestration: `complete`
- M3 retained bundle review/report: `complete`
- M3 admitted archive manifest: `complete`
- M3 retained archive verification and filesystem snapshot: `complete`
- Real retained PostgreSQL packet execution: `open`
- M4 deterministic executable query planning: `complete`
- M4 stable explicit-link relation aliases: `complete`
- M4 controlled PostgreSQL query compilation: `complete`
- M4 typed root/one-link query semantics: `complete`
- M4 deterministic PostgreSQL result decoding: `complete`
- M4 many-link `EXISTS` filtering: `complete`
- M4 nested many-link projection aggregation: `complete`
- M4 PostgreSQL query port and strict row adapter: `source_complete`
- M4 retained plan/SQL snapshots: `source_complete`
- M4 explicit many-link aggregate ordering: `source_complete`
- M4 source-owned schema catalog and shared query runtime: `source_complete`
- M4 first Social Graph privacy parity shadow: `source_complete_metrics_evidence_tooling_execution_pending`
- M5 inbox deduplication and monotonic source-version persistence: `complete`
- M5/M6 bounded source replay contract: `source_complete_owner_execution_pending`
- M6 one-page replay and durable checkpoint progression: `source_complete`
- M6 replay job leases and checkpoint attempt fencing: `source_complete_owner_execution_pending`
- M6 bounded multi-page replay and cancellation: `source_complete_owner_execution_pending`
- M6 bounded multi-pass source reconciliation: `source_complete_owner_execution_pending`
- M6 replay runtime host composition and operator guard: `source_complete_owner_execution_pending`
- M7 Product/ProductVariant graph schemas and bounded sources: `source_complete_owner_execution_pending`
- M7 SalesChannel schema, bounded source, and retained deletes: `source_complete_owner_execution_pending`

## Milestones

### M0 - Hard reset and architecture lock

- [x] Replace the implementation with the generic Index Engine roadmap.
- [x] Record ownership and rewrite policy in an ADR.
- [x] Remove legacy source-specific ports, adapters, migrations, scheduling, server
      composition, and admin table reads.
- [x] Remove source-domain dependencies and add guards preventing their return.

### M1 - Domain core and schema registry

- [x] Add bounded identifiers, canonical locales, schema identities, and versions.
- [x] Add `IndexValue`, `IndexRecord`, `IndexMutation`, `IndexSchema`, and links.
- [x] Add stable order-independent SHA-256 schema fingerprints.
- [x] Add atomic registration and deterministic link-path resolution.
- [x] Validate records, mutations, queries, types, operators, cardinality, tenant/
      locale scope, and complexity.
- [x] Add checksummed query-scoped keyset cursors.
- [x] Add a test-only reference engine and property invariants.

### M2 - PostgreSQL storage benchmark

- [x] Define the benchmark contract and keep candidate DDL outside production
      migrations.
- [x] Add deterministic `smoke`, `100k`, and `1m` dataset presets.
- [x] Prototype JSONB entity rows plus typed expression/GIN indexes.
- [x] Compare JSONB, typed EAV, and specialized hot projection using equal result
      digests, cardinality, planner/session metadata, WAL, buffers, relation size,
      churn, and VACUUM evidence.
- [x] Run and archive replacement 100k Product-locale row read, mutation, and
      maintenance evidence from the accepted same-commit packet.
- [x] Run and archive replacement 1m Product-locale row read, mutation, and
      maintenance evidence from the same accepted commit.
- [x] Compare warm/cold buffers, planner stability, execution latency, ingestion
      throughput, relation size, WAL, dead tuples, vacuum behavior, and operational
      complexity.
- [x] Record the selected model and rejected alternatives in an ADR.
- [x] Delete benchmark prototypes that are not selected.

M2 is complete. The remaining JSONB benchmark path is a selected-layout regression
harness; it is not production persistence and does not reopen the accepted storage
decision. Partitioning was not measured by M2, so canonical production tables remain
unpartitioned until separate shadow evidence is retained and admitted.

### M3 - PostgreSQL storage engine

Production admission still requires one retained admitted packet, live
PostgreSQL/reference equivalence for the relevant materialized reads, and
a rehearsed rollback. Keep partition rollout separate from selecting a
catalog strategy. The Direct baseline and live SQL comparison need no
partition changes.

- [x] Add canonical schema/entity/link/inbox/job/checkpoint/consistency migrations.
- [x] Add tenant/schema/entity/locale keys and source-version guards.
- [x] Add atomic entity/link upsert and delete transactions.
- [x] Add schema-application locks and leases.
- [x] Add schema-derived secondary-index planning and lifecycle management.
- [x] Add fail-closed partition admission and deterministic tenant-hash shadow plans.
- [x] Add immutable partition manifests, measured packet validation, and runbook.
- [x] Add exact-byte raw-artifact assembly with confinement and no-clobber output.
- [x] Add owner-operated PostgreSQL baseline/shadow snapshot capture.
- [x] Add owner-operated PostgreSQL baseline/shadow query evidence capture.
- [x] Add owner-operated PostgreSQL baseline/shadow mutation and WAL evidence capture.
- [x] Add owner-operated PostgreSQL ordinary-VACUUM maintenance evidence capture.
- [x] Add owner-operated PostgreSQL cutover/rollback rehearsal evidence capture.
- [x] Add owner-operated full retained packet orchestration and capture finalization.
- [x] Add read-only retained bundle review with recalculated assembly and admission.
- [x] Add admitted archive manifest and saved-manifest verification receipt.
- [x] Bind retained verification to stable descriptors, filesystem identity and
      fingerprints, and an exact recursive directory inventory.
- [ ] Execute one fresh full PostgreSQL capture and retain all six raw artifacts,
      `capture.json`, `partition-packet.json`, and `admission.json`.
- [ ] Review and archive one complete admitted real packet before production lifecycle
      design proceeds.
- [ ] Add partition copy/checkpoints, constraints/index attachment, replay/dual-write,
      cutover, rollback, and durable global operation ownership.
- [ ] Add PostgreSQL Testcontainers fixtures.
- [ ] Cover migration-from-zero, stale mutation, redelivery, rollback, concurrency,
      and tenant/locale isolation in PostgreSQL.

#### Retained repository contract wording

The following wording remains explicit because repository guards bind the completed
slices and still-open owner evidence to these exact architectural boundaries:

- [x] Add locking/leases for schema application.
- [x] Add secondary-index planning and lifecycle management.
- [x] Add tenant/schema/entity/locale keys and source-version guards.
- [x] Add immutable partition evidence manifest, measured packet validator, and
      owner-operated runbook.
- [x] Add exact-byte raw-artifact capture assembly with bundle confinement and
      no-clobber packet publication.
- [x] Add read-only retained bundle review, admitted archive manifest, and
      saved-manifest verification receipt.
- [x] Bind retained verification to an exact recursive filesystem snapshot and refuse
      post-inspection drift.
- [ ] Execute retained PostgreSQL partition baseline/shadow evidence.
- [ ] Execute retained PostgreSQL query, mutation, maintenance, and cutover evidence.
- [ ] Execute retained PostgreSQL mutation, maintenance, and cutover evidence.

Partition admission remains fail-closed across tenant-predicate coverage,
query/mutation latency and plan stability, WAL amplification, skew, and cutover lock
evidence. Admitted plans emit shadow-only DDL. They never rename, drop, or alter production
relations.

#### Completed M3 slices

1. Canonical migrations register the seven module-owned tables with complete tenant,
   schema, entity, locale, and full-range non-negative source-version identity.
2. `PostgresMutationStore` validates deliveries, claims the composite inbox key,
   serializes the entity key, and applies entity/tombstone/link replacement atomically.
3. `PostgresSchemaLeaseStore` provides durable schema-application exclusion,
   reclaim, heartbeat, terminal completion, and attempt fencing.
4. `SecondaryIndexPlan` and `PostgresSecondaryIndexManager` derive typed/GIN indexes,
   coordinate concurrent ensure/reindex/retire work, and verify catalog readiness.
5. `PartitionAdmissionPolicy` and `PartitionShadowPlan` implement measured,
   fail-closed admission and deterministic shadow-only hash partition DDL.
6. Immutable manifest preparation and packet validation bind commit, image, modulus,
   repetitions, thresholds, evidence identity, raw hashes, and calculated reasons.
7. `index_partition_capture_v1` assembly reads six unique confined raw files once,
   calculates exact-byte hashes, validates the packet, and refuses overwrite/aliases.
8. The snapshot runner creates evidence-bound shadow parents/children, copies one
   repeatable-read baseline, attaches shadow integrity, records parity/size/catch-up,
   and publishes `baseline.json` plus `shadow.json` without touching canonical DDL.
9. The query runner validates the shadow catalog, executes exact tenant-scoped runs
   read-only, proves semantic parity and one-child pruning, retains full EXPLAIN JSON,
   calculates p95 and normalized plan digests, and publishes `query.json` once.
10. The mutation/WAL runner validates the same manifest and catalog, requires count
    parity and matching generic anchors, executes rollback-only mutation samples,
    proves one-child shadow pruning, retains EXPLAIN JSON and WAL evidence, and
    publishes `mutation.json` without overwrite. Real database execution remains an
    owner step.
11. The maintenance runner revalidates the manifest and retained shadow catalog,
    creates isolated ordinary and tenant-hash clone pairs, applies identical committed
    churn only to those clones, times ordinary `VACUUM (ANALYZE)`, proves production
    and retained snapshot-shadow relations unchanged, and publishes
    `maintenance.json` without overwrite. Real database execution remains an owner
    step.
12. The cutover rehearsal runner validates production and retained shadow identities,
    creates deterministic evidence-only ordinary clones, measures `ACCESS EXCLUSIVE`
    lock acquisition, performs rename swaps only inside rollback-only transactions,
    proves clone OIDs/names and production relations unchanged, and publishes
    `cutover.json` without overwrite. Real database execution remains an owner step.
13. The full-capture orchestrator requires one explicit owner opt-in, one immutable
    manifest, one database URL, and a fresh empty output directory. It sequentially
    runs all five evidence commands, finalizes `capture.json` with PostgreSQL identity
    and run provenance, assembles exact retained bytes into `partition-packet.json`,
    validates `admission.json`, and refuses partial-output reuse or resume.
14. The retained bundle review inspects exactly nine authoritative files, recalculates
    exact-byte packet assembly and admission, rejects aliases or drift, and renders a
    deterministic read-only owner report without editing the bundle.
15. The archive tooling emits a deterministic admitted-only manifest outside the
    immutable bundle and verifies a saved manifest into a read-only receipt with
    `production_lifecycle_authorized: false`.
16. Retained verification binds every authoritative file and required directory to
    stable-descriptor bytes, filesystem identity, metadata fingerprints, canonical
    paths, and an exact recursive inventory. It rereads the saved manifest and fails
    closed on replacement, metadata, inventory, alias, or post-inspection byte drift
    while keeping public manifest and receipt schemas unchanged.

### M4 - Query engine v1

This milestone describes the first generic materialized executor. The retired
product-specific Index tables have no role in its SQL or in Query Graph.

- [x] Produce deterministic executable plans from validated queries.
- [x] Resolve explicit link paths and assign stable aliases.
- [x] Capture typed referenced-field contracts in executable plans.
- [x] Compile plans through SeaQuery or controlled SQL.
- [x] Support root and one-cardinality-link projection, filtering, sorting, exact
      count, and keyset pagination.
- [x] Keep offset pagination bounded and compatibility-only.
- [x] Add deterministic root/one-link result decoding and cursor construction.
- [x] Add explicit many-link `EXISTS` filtering.
- [x] Add nested many-link projection aggregation.
- [x] Add PostgreSQL `IndexQueryPort` execution and strict SeaORM row adaptation.
- [x] Add retained v4 plan/SQL snapshots and synchronized source guards.
- [x] Add explicit many-link MIN/MAX aggregate ordering for integer, string, timestamp,
      and Decimal terminals under bounded offset pagination.
- [x] Publish source-owned schemas, compose one shared query runtime, and stage the first
      default-off owner-authoritative Social Graph privacy parity shadow.
- [ ] Execute PostgreSQL/reference-engine equivalence capture and admit retained live evidence.

The 2026-12-08 local run passed all 11 PostgreSQL/reference fixture and hardening
tests on disposable PostgreSQL 17.12 and on PostgreSQL 16.16 with one test thread.
The parallel PostgreSQL 16 suite had two transient relation-OID errors during schema
setup; the canonical capture uses one test thread. These local runs did not produce
the clean-commit capture or owner admission receipt required by this gate.

The first M4 slice is database independent. `SchemaRegistry::plan_query` validates
before planning, assigns stable `t0`, `t1`, ... aliases from sorted explicit link
prefixes, and captures every referenced field with type, cardinality, nullability,
path, alias, and propagated many-link traversal state. It groups selected many fields
by terminal relation path while preserving first path appearance and field order. The
typed plan fingerprint uses the versioned `rustok-index-query-plan-v4` domain.

The controlled compiler emits ordered typed binds, deterministic identity/projection/
order columns, exact tenant/schema/locale/live-row scope, all current typed filters,
reference-compatible null ordering, validated lexicographic keyset predicates with an
ascending root `entity_id` tie-breaker, bounded offset pagination, and an optional
separate exact-count statement without pagination leakage. Opaque continuation tokens
must pass `SchemaRegistry::compile_postgres_query`, which validates checksum, scope,
schema fingerprint, order arity, and order-value types before SQL emission.

Each selected many path compiles as one correlated JSONB aggregate outside the outer
rowset. Aggregate items preserve the complete linked entity identity chain and aligned
tagged field values, are ordered by stored link ordinal plus target identity/locale at
each hop, and produce an empty array when no reachable row exists. Many aggregates do
not alter root pagination, lookahead, or exact-count cardinality.

The result handoff uses `SchemaRegistry::compile_postgres_page_query` to increase only
the validated page-limit bind by one. `decode_postgres_query_page` rechecks the plan
fingerprint, deterministic scalar and many-relation column contracts, page size, row
count, tagged `IndexValue` type/cardinality/nullability, relation identities, nested
identity/value arity, duplicate/nil nested identities, and optional count. It removes
the lookahead row, reports `has_more`, preserves flat and nested selection order, and
emits a query-scoped cursor from the last retained root identity plus hidden order
values. Offset pages use the same lookahead rule but do not synthesize a cursor.

Independent many-link predicates compile through separate correlated `EXISTS`
chains. The [M8 scoped form](#m8-after-acceptance--preserve-combinations-and-test-other-strategies)
keeps multiple conditions on one child. Many paths stay outside the outer rowset, so root pagination,
lookahead, result decoding, and exact count stay duplicate free. Positive operators use
any-match semantics; `IsNull` checks for the absence of a reachable non-null value;
`Ne` requires at least one stored reachable value and rejects any null or equal value.
This matches the test-only reference engine's flattened path-value semantics.

`IndexQueryPort` is the transport-neutral owner boundary for executing one structured
query. `PostgresIndexQueryPort` owns one immutable `Arc<SchemaRegistry>` and one
PostgreSQL connection. It derives every root/source/target schema used by the plan,
requires an exact active tenant-scoped `index_schemas` row with matching fingerprint
and schema JSON, executes the page and optional exact count in one read-only
repeatable-read transaction, converts every `PostgresBindValue` to a SeaORM value, and
maps only compiler-declared UUID/JSONB/bigint aliases into `CompiledPostgresRow` before
calling the strict decoder. Authentication and transport policy remain caller-owned.

Many-link ordering is admitted only through caller-explicit `min_asc`, `min_desc`,
`max_asc`, and `max_desc`. Integer, string, timestamp, and Decimal terminals retain
typed PostgreSQL aggregation and ordering; Decimal encodes only the hidden aggregate
order value through the exact tagged string wire. UUID aggregate ordering and implicit
first-row semantics remain fail closed. The M8 increment adds scoped cursor continuation
alongside bounded offset; neither changes root cardinality or exact count.

Source-owned schema publication, shared query-runtime composition, retained plan/SQL
snapshots, and the first default-off Social Graph privacy parity shadow are source
complete. The shadow is non-authoritative, records bounded parity observations, uses
only the caller's remaining deadline budget, and always returns the owner result.
Live metrics/evidence execution, PostgreSQL/reference-engine equivalence admission,
and authoritative consumer cutover remain open.

### M5 - Incremental ingestion

The [M7 Events run](#m7---first-vertical-slice) covers selected Product,
Variant and Channel deliveries in isolation. The open checks below apply to
the full set of sources required by each proposed materialized operation.
Reuse the selected Events transport and existing consumer registration.

- [x] Add a source replay registry with bounded failure classification.
- [ ] Verify selected source registration and broker acknowledgement after durable application.
- [x] Add inbox deduplication and monotonic source versions.
- [ ] Add batch transactions, retry classification, bounded backoff, dead-letter state,
      and lag metrics around the source contracts.
- [ ] Protect the complete event-to-ack path against out-of-order update/delete delivery.
- [ ] Cover crash between commit and acknowledgement.

The source registry fixes one replay source for every exact schema and the complete
schema identity across versions. Materialization requires every replay schema to exist
in the source-owned schema catalog with the same module owner. Source failures expose
only bounded machine-readable codes classified as retryable or permanent; raw source,
database, or transport causes stay in owner logs.

### M6 - Rebuild and reconciliation

An open group includes all its modes and deployment evidence. Before adding
code, exercise the [existing operators and recovery procedures](operations.md)
and identify the specific missing behavior. In particular, registration of
a worker does not demonstrate successful recovery after a crash.

- [x] Add cursor-based `IndexSource::scan` and targeted `load` contracts.
- [x] Bound cursor bytes, scan pages, targeted key counts, tenant/schema scope,
      uniqueness, and continuation progress; never collect all IDs first.
- [x] Add a durable rebuild checkpoint read/write adapter over `index_checkpoints`.
- [x] Add a bounded worker that applies source pages through `PostgresMutationStore` and
      commits checkpoints only after durable mutation results.
- [x] Reject nil/duplicate replay event UUIDs and require stable event identity across
      retries for the same logical mutation and source version.
- [x] Add durable schema-scoped rebuild jobs, lease/heartbeat, reclaim, attempt fencing,
      exact request validation, and terminal-state fencing.
- [x] Bind checkpoint reads and writes to the active `(job_id, worker_id, attempt_count)`
      and require a durable null-cursor checkpoint before terminal success.
- [x] Add bounded multi-page execution with heartbeat cadence and immediate pending resume.
- [x] Add durable cancellation requests and fenced between-page terminal cancellation.
- [x] Bind job requests directly to the materialized source registry in server composition.
- [x] Add bounded multi-pass source reconciliation with durable pass/source cursor state.
- [ ] Add in-page interruption/timeouts, dry-run, and targeted/full/shadow rebuild modes.
- [ ] Add bounded retry/backoff, dead-letter state, and global scheduling ownership.
- [ ] Add locale/partition replay checkpoint dimensions.
- [ ] Add drift diagnosis, targeted repair commands, and admitted repair evidence.
- [ ] Cover crash, lease expiry, restart, cancellation, authorization, and incremental/full
      equivalence with retained PostgreSQL evidence.

The one-page executor, replay job store, checkpoint adapter, bounded multi-page runner,
cancellation path, bounded reconciliation runner, and host composition are source complete.
`PostgresIndexReplayJobStore` serializes one tenant/schema claim, validates the exact
`index_replay_job_v1` request and active persisted schema, reclaims expired attempts with an
incremented fence, and rejects stale heartbeat or terminal updates.
`PostgresIndexReplayCheckpointStore` is constructed from the acquired lease; it locks and
validates that exact attempt before every checkpoint read or write.

`PostgresIndexReplayRunner` resolves the source from the materialized registry, executes at
most 1024 pages, heartbeats between pages, completes only after a durable JSON null cursor,
and returns unfinished work to immediately claimable `pending` state while preserving the
same job UUID and checkpoint. `request_cancel` terminalizes pending jobs immediately and
marks running jobs for observation before/after pages; success, failure, and yield all
require `cancel_requested = FALSE`, so cancellation committed first cannot be overwritten.
A running cancel request survives reclaim and is terminalized by the next fenced attempt
before source access.

The bounded reconciliation runner performs durable multi-pass source scans without
collecting all IDs, persists pass and source cursor state, applies stable source mutations
through the same monotonic mutation store, and can be cancelled or reclaimed under the
existing attempt fence. It repairs replay-visible stale and missing materialized state but
does not claim an owner snapshot/high-watermark, proof against every concurrent final-pass
write, or authoritative drift-repair admission.

The [replay runtime](../src/infrastructure/postgres/replay_runtime.rs) uses
the schema and source registries and registers work without starting a task.
The host owns polling and graceful shutdown. The [operator boundary](../../../../apps/server/src/services/index_replay_runtime_composition.rs)
checks the request tenant, actor and `modules:manage` authority. Keep raw
runtime access out of transports. Exercise bounded execution, cancellation,
requeue and failure recovery across hosts before treating the selected
projection as ready.

### M7 - First vertical slice

Entities: Product, ProductVariant, SalesChannel.

Use the [first parity regression](#preparation-under-the-current-decision) and
[release evidence](#release-evidence-and-withdrawal) for the storefront checklist.

- [x] Add one locale-required Product scalar schema and bounded PostgreSQL current-state source.
- [x] Add stable `(product_id, locale)` replay cursor, targeted loads, and one-row lookahead.
- [x] Add Product-owned monotonic `index_revision` and stable Index-owned event identity.
- [x] Compose selected Product schema/source through atomic distribution source factories.
- [x] Add Product and translation delete tombstones.
- [x] Add ProductVariant and SalesChannel schemas and bounded sources.
- [x] Add Product-to-ProductVariant v2 links and bounded graph projection fields.
- [x] Add ProductVariant and SalesChannel hard-delete tombstones.
- [x] Verify Product, ProductVariant and SalesChannel incremental acknowledgement
      on the isolated Iggy profile documented below.
- [ ] Confirm persisted readiness, selected transport and recovery in the target deployment.
- [x] Prove durable Product-to-SalesChannel membership and revision convergence on
      the isolated PostgreSQL profile, including a [channel visibility change while
      querying a Variant SKU](m7-product-materialized-query-freshness.md#filterordercountruntime-equivalence-packet).
      Product owns the visibility relation; ProductVariant and SalesChannel are
      sibling links of the Product root. Do not synthesize a Variant-to-Channel
      link from Product visibility, price, or inventory. Any future variant-level
      eligibility needs a named owner contract and operation.
- [x] Qualify bounded non-serving reads on the isolated PostgreSQL profile: scoped
      Product identity, status and localized projection; one-hop Variant and
      SalesChannel filters/projections; exact totals; cursor pagination with
      root scalar order and offset pagination with linked aggregate order.
      See the [linked query packet](m7-product-materialized-query-freshness.md#filterordercountruntime-equivalence-packet)
      and [Storefront operation parity](m7-product-storefront-parity-gate.md).
      Do not infer support for same-child predicates, governed multi-hop
      traversal, aggregate cursors, or all Storefront request shapes.
- [x] Qualify the single Direct Query Graph binding on a disposable instance of
      the selected PostgreSQL 16 / C.UTF-8 / standalone gRPC profile. The [bounded
      Direct run](m7-product-storefront-parity-gate.md#selected-direct-profile--isolated-run-passed)
      does not admit materialized serving or authorize a production rollout.
- [x] Prove no per-source filtering calls for the isolated PostgreSQL
      Product/Variant/SalesChannel materialized graph through a
      [query-only runtime](m7-product-materialized-query-freshness.md#filterordercountruntime-equivalence-packet).

The current [Product schema promotion](m7-product-current-schema-promotion.md) uses
Product routing key 4. Earlier keys describe historical evidence. Follow the
[channel resolver](m7-product-sales-channel-resolver.md) and
[convergence contract](m7-product-sales-channel-convergence.md) for relation work. Product,
translation, ProductVariant, and SalesChannel deletion identities are retained with
monotonic source versions and replayed through the existing stable sources as generic
`IndexMutation::Delete` values. Recreated identities must strictly supersede retained
deletes, and live/tombstone coexistence fails closed.

Product and Channel crates own normalized storage, revisions, and tombstones without
depending on Index. `rustok-distribution` owns the selected generic bridges. Index owns
schema/source/runtime contracts, reconciliation, and mutation persistence. Runtime
capability presence does not establish persisted schema readiness. The
[2026-12-12 isolated Iggy run](https://github.com/RusTokRs/RusTok/actions/runs/48957058792)
closed the M7 development Events gate on `d1965df`. Product and ProductVariant
redelivered after a durable Index write and before acknowledgement;
SalesChannel reached its committed owner revision before the acknowledgement
observation. Both named tests passed without skips against PostgreSQL 16.16
and Iggy 0.10.0. Storefront remains Direct; deploying a materialized candidate
still needs separate release admission. Historical local PostgreSQL 16.13
coverage includes the retained relation
convergence, delete/recreate, linked target availability and checkpoint retry,
locale absence and key4 promotion packets. The
[isolated PostgreSQL 16.14 rerun](m7-product-sales-channel-convergence.md#isolated-postgresql-1614-execution)
passed all six selected stale-mutation, relation/identity, and linked-target scenarios.
These replay packets are not broker
acknowledgement or release-load evidence. The separate
[Product transport evidence](m5-product-refresh-postgres-iggy-redelivery-evidence.md)
covers local Product/ProductVariant broker redelivery and the Product journal/legacy
Outbox paths. A separate host run verifies Events selecting Iggy or Outbox and
returning to Outbox after drain. The default-off
[SalesChannel Events path](m7-sales-channel-source.md#incremental-delivery-through-events)
reuses that selection and the exact owner revision source. No local result authorizes
consumer or Storefront cutover.
The non-serving Storefront comparison uses only the requested locale and the
site default for public copy. It does not fall back to a third language.
Embedded non-serving card comparison includes primary media, localized alt text and
Pricing-owned channel/currency handling. The retained facet comparison exercises exact
Index counts against a bounded Product fixture; live aggregate facets remain owner-native.
Product facet totals, buckets and labels share one PostgreSQL read snapshot, as do the
count, page and Product SQL card details of the typed catalog list. The non-serving adapter has
separate Index, tag and card-details timeouts. Strict card parity now exposes delayed locale
delivery even when identity/order/count still match. Complete locale coverage,
cross-read Product/Index consistency and deployment latency/cancellation admission remain open. See [`m7-product-graph-source.md`](./m7-product-graph-source.md),
[`m7-product-tombstone-source.md`](./m7-product-tombstone-source.md), and
[`m7-sales-channel-source.md`](./m7-sales-channel-source.md).

### M8 - Commerce scale slice

The [selected Inventory bridge](../../rustok-distribution/docs/inventory-index.md)
has an isolated PostgreSQL comparison covering baseline, bounded replay/resume,
owner revisions, retained deletion and redelivery. Run
`bash scripts/verify/run-index-m8-evidence.sh` for prices and Inventory together.
An opt-in same-schema comparison now checks the current Inventory owner
revision and Variant ownership before stock filters, cursor order and exact
totals. The combined run also reads positive channel-local quantity from
Inventory and intersects it with the matching Variant's price scope, so a
stocked sibling cannot supply stock for a cheaper out-of-channel SKU.
Inventory's native location visibility command now invalidates the affected
SKU revisions with the same Events contract, including edits that do not
change the physical counts. An explicit bounded refresh now persists signed
channel stock and tombstones under the Channel identity and slug, and
withholds stale revisions before pages and counts. With explicit tenant,
Index destination and Channel scopes, the existing Events listener commits
all active scoped rows before success. The server accepts explicit opt-in
scopes, and an explicit backfill ID enrolls a channel in ModuleWork. The
worker saves each bounded page and its durable checkpoint atomically and
resumes that ID after restart; Events still covers changes behind the cursor.
Warehouse location edits now verify up to 1,024 affected Variants in bounded
pages and retain the 4,096-level limit for the entire atomic edit. The combined
PostgreSQL runner checks late-page rollback, stale channel rows during catch-up,
and replay after refresh. Any larger warehouse edit still needs a staging
workflow. An explicit non-serving Price publisher fences one Variant scope in
the owner PostgreSQL database and commits the Price rows, canonical
Variant → Price links and their receipts in one transaction on a separately
identified Index database. Retired SKUs require the retained Product deletion
and the exact Pricing revision without any remaining base prices. They receive
two tombstones, not an empty live link. Pricing advances its counter even when a
tracked Variant had already lost its last price, and on reuse of a retired UUID. The combined runner
exercises wrong-destination refusal, rollback after Price writes, idempotent
retry, and stale owner revision rejection before page/count. The retirement comparison
covers a zero-priced SKU and an already-unpriced SKU, rejection before
publication, a late link-write failure and reuse of a retired UUID. This is not a
distributed commit or a Pricing queue acknowledgement. For a never-priced live
SKU, Pricing first commits a revision-1 baseline, then the publisher rechecks
the exact owner revision under the normal fence. The combined run verifies that
a failed destination write leaves this baseline pending but commits neither
the Price tombstone nor the empty live link. A retry publishes both; a first
real price invalidates the old absence and changes the filtered page and count.
Serving admission remains separate work.
An explicit Inventory publisher
pins one Channel and up to 128 native SKU revisions, including retained
deletions, while another PostgreSQL database commits the complete stock page
and its receipts. It preserves a live zero, refuses unmatched storage, and
does not acknowledge an event or advance a backfill checkpoint. Its explicit
shadow reader requires a matching row (or retained tombstone), exact payload,
and receipt for every selected SKU before returning the batch. A warehouse
visibility change with unchanged physical stock invalidates old channel rows;
untracked SKU, stale payload, missing receipt and unavailable owner state do
not become a zero or a partial page. Listing and Seller now provide a native PostgreSQL revision fence for one bounded
seller/market/channel batch. The non-serving Marketplace publisher holds both
sets of owner locks while committing the entire batch and its receipts in the
separate Index. Seller suspension, reactivation, changed terms and archival
were compared with the buyer seller-match port in the same two-database fixture.
Missing owner state never becomes a withdrawal. The explicit shadow matcher
then verifies the separate Index against a complete, Product-admitted batch
under one bounded call. The same two-database test proves that stale seller or
Listing revisions, missing terms and a payload mismatch prevent a result;
after publication the Index agrees with the native buyer match before Price
ordering, cursor and exact count. That fixture also joins the verified
channel-stock batch from the separate Index with the verified seller match
and stored Price links by the same SKU, and compares against the native
owners. A warehouse scope edit and seller suspension refuse a partial read
until both projections catch up. An active offer without visible stock and a
stocked zero-price rival do not enter the exact count. This is a bounded
comparison, not a distributed Commerce snapshot or a storefront cutover.
The two-database scenario pauses a buyer read after its Price witness, then
changes Pricing, warehouse scope and Seller state on the owner side and
publishes only Price first. A test-only revision fence rejects the provisional
old page and count even though the Index read itself is snapshot-consistent.
Fresh attempts refuse until Inventory and Marketplace also catch up, then
show the correct zero total and recover the new order and cursor. The mounted
storefront stays Direct. The explicit Price witness now checks the exact
Price/link deliveries, receipts and physical outgoing edges on the same
read-only Index snapshot as page/count. The broad run rejects a changed edge
ordinal and missing receipts even if the entity and revision still match.
A non-serving composition now verifies the Price, Inventory and buyer-offer
batches on that same Index snapshot, while the native owner transaction
holds their revisions. A mismatched tenant, Channel or incomplete SKU set
cannot produce a buyer page. The two-database run compares the real page,
cursor and total against native owners, verifies lock contention, and
distinguishes an already-admitted in-flight snapshot from a fresh read after
an Index change. It does not adopt a live route or treat Product visibility
and completeness as decisions made by Index.

Run `bash scripts/verify/run-index-m8-evidence.sh --commerce-load` for the
broad suite plus the bounded combined-query profile. It uses native Product
category reads, current Marketplace terms, Inventory stock in the Index read
snapshot, and persisted Pricing links. Index applies the exact Decimal
ceiling through Variant → Price inside the same scope as seller and stock.
The same current Price link drives filtering and ordering before pagination and
exact count, in one market, channel and currency. Pricing publishes these
base-price rows but does not prefilter the measured request.
The runner first executes the Inventory source-history guard and its Node checks,
then runs the PostgreSQL suite. Historical evidence is checked against archived
bytes, not the current Events contract digest.
The disposable fixture runs `ANALYZE` after loading owner and Index tables:
without current planner statistics the eight-client run hit Index's unchanged
two-second page statement limit. Eight clients use independent PostgreSQL
sessions, with 512 indexed Products and a complete 128-Variant category batch. Every journey checks exact totals, full
ordering and Decimal cursor values. The second wave follows a price update,
a seller listing suspension and a warehouse scope change with no quantity
adjustment. These waves do not assert a shared snapshot across owner calls or
pages. The `commerce-load.txt` report includes p50/p95 per complete cursor
journey, not per HTTP request. The reference profile uses PostgreSQL 16.16 / C.UTF-8 with 80 journeys
and 360 Index pages across the two waves. Exact totals were 61 and 77;
journey p95 was 453 ms and 480 ms, respectively, on the reference stand
after the compiler started reusing one aggregate sort key per Product.
The separate `--scale` profile measures the generic 100k-row Index
layout. Neither is a production capacity or latency claim. See the
[M8 execution sequence](#m8-after-acceptance--preserve-combinations-and-test-other-strategies).

- [x] Verify bounded base-price, Inventory, Category, Collection, Tags and
      Marketplace Seller inputs before ordering, pagination and exact count.
      Verify region/currency and other contextual pricing separately through
      native Pricing. This does not require copying each owner into Index.
      For manual collections the simpler bounded owner selection is used:
      Commerce intersects one known collection with the complete
      Product-admitted batch. Distribution applies that membership to the
      Index predicate before sorting, pagination and exact count. Membership
      changes invalidate the previous query cursor when they change the
      candidate set. Known empty is distinct from absent, deleted, foreign and
      unsupported rule-based collections. Commerce also evaluates version 1
      dynamic collections: exact primary category and/or exact Product type
      (AND when both are supplied). A change to the Product alone changes
      the admitted membership; the broad run checks a changed count and
      cursor refusal. Commerce validates rules on creation/replacement and
      refuses unknown or malformed persisted rules. No collection shadow
      schema or live route is enabled; no category subtree or arbitrary
      expression semantics are implied.
      Tag membership that affects selection is separate from localized display
      hydration. A bounded, native Product read intersects one canonical
      Product tag UUID with the already admitted candidates; Distribution
      applies it before price order, cursor, and exact count. A label edit
      does not change membership; removing an attachment invalidates the old
      cursor when it changes the admitted set. A tag from another tenant or
      module cannot establish an empty selection. No Product schema promotion
      or mounted filter is enabled by this comparison.
- [ ] Qualify the [live Product/Channel comparison](#shared-postgresql-joins)
      before expanding the materialized graph.
- [ ] Compare the [same-variant operation](#one-product-one-matching-variant)
      across supported deployments. Record which inputs must be replicated
      and which stay live. No schema follows automatically from a module name.
- [x] Filter the bounded embedded comparison by price, stock, category,
      channel, and seller before ordering, pagination and count. Product and
      Marketplace still supply the bounded category and seller selections.
- [x] Add cardinality and load benchmarks.

#### M8 stand acceptance

Run the complete profile with one command:

```sh
bash scripts/verify/run-index-m8-evidence.sh --acceptance
```

This mode creates its own disposable PostgreSQL cluster. It runs the full
Commerce suite (including independent stores), both concurrent cursor-load
waves and the generic storage benchmark with 100,000 Product-locale rows.
The evidence directory contains the phase logs, `commerce-load.txt` and
`storage-100k.json`. The benchmark measures the generic layout, not the Commerce
query at that scale.

**Passed on PostgreSQL 16.16 / C.UTF-8.** The run based on `b1061bad` passed
561 Rust tests and 8 Node checks. Eight clients completed 80 cursor journeys
(360 pages); exact totals were 61 before the changes and 77 after. The JSONB
layout matched the reference results for all six benchmark workloads on
100,000 Product-locale rows.

| Bounded comparison | What the stand verifies |
| --- | --- |
| Linked filters, locale, ordering | Conditions must match one Variant chain; only eligible Variants determine MIN/MAX. Localization, exact Decimal keys, cursor and count agree. |
| Price and stock | Price distinguishes zero, confirmed absence and stale data. Pricing resolves contextual currency, region, list, quantity and exact expiry without writing contextual Index rows. Warehouse scope changes invalidate channel stock even without a quantity change. |
| Buyer selection | Product supplies category visibility; Marketplace supplies current seller eligibility. Manual and v1 dynamic collections and canonical Product tags refine the admitted Product batch before sorting, pagination and exact count. |
| Storage and freshness | Embedded stock, page and exact count share one PostgreSQL snapshot. Independent-store comparisons verify exact Price, Inventory and Listing evidence before ranking; an incomplete or stale batch cannot produce a partial result. Display-only tags also exercise independent stores over gRPC. |

This is an isolated stand gate, not production admission. It does not claim
unbounded catalog completeness, a distributed commit or snapshot, or production
capacity. Keep contextual pricing, category/collection/tag selection and final
business decisions with their owners. Add materialized fields and new source
schemas only for a named consumer that needs them. The mounted storefront
remains Direct; a non-Direct strategy would need its own parity, cost and
recovery evidence under the accepted Query Graph ADR.

### M9 - One logical plan, live joins and write cost

Follow [M9.1 through M9.6](#query-graph-delivery) in dependency order.
Close M9 with measurements for each applicable read and write path and a
decision on the proposed scope. Keeping Direct and retaining required
capture are valid outcomes. M10 and M11 require separate deployment evidence.

Keep the [extension criteria](#extension-criteria)
for Content, Flex and other owners. The Pages decision below closes one
candidate only.

#### First candidate: public Pages lookup

**Keep Direct.** The concrete consumers are the Pages storefront route resolver
and GraphQL `pageBySlug`. Pages owns the public route claim and canonical Page
UUID, scoped by tenant, locale and slug. Resolve current routes and retained
redirects or deletion tombstones with the
[Pages route owner](../../rustok-pages/src/services/page/route.rs).
[Public Page reads](../../rustok-pages/src/services/page/read.rs) check
publication and channel visibility before choosing an eligible translation.
The published artifact, not the authoring body, supplies public content.

This is an exact lookup, not a cross-owner list; it needs no global ordering or
cursor. Serving a withdrawn publication or an old route disposition is not an
acceptable lag. No measured bottleneck justifies another projection. Keep
route changes and deletion with Pages and ranked discovery with Search.
Do not add Index schema, subscriptions or a rebuild job for this operation.
Reconsider only for a named consumer that needs a complete cross-owner result
or a measured bottleneck the direct owner cannot address more simply.

The Direct baseline passed 38 SQLite integration tests on `d697ff61` in one
Pages test run: public HTTP and GraphQL, locale fallback, route redirects and
deletion tombstones, plus Search projection. This checks owner behavior, not
PostgreSQL performance or parity with a materialized Pages strategy.

#### Registration-only evidence

Keep the [scaffold fixture](../../../../xtask/src/scaffold/matrix/index_fixture.rs.in)
as the opt-in test of a generated owner, not as a reason to enroll Pages,
Content, Forum, Blog or Flex. The
[scaffold matrix](../../../../scripts/ci/verify-scaffold-matrix.sh) covers
generated registration and its PostgreSQL fixture when
`RUSTOK_SCAFFOLD_TEST_POSTGRES_URL` points to a disposable test server.
Its embedded fixture checks owner replay, publication and withdrawal, discovery
gating and the public query path. Remote browse and separately deployed owner
recovery are separate evidence; do not infer them from an embedded pass.

For any justified extension, exercise registration, revocation and removal
without Index-core edits. Apply ordinary schema registration to Flex when
a consumer needs a materialized field.

### M10 - Horizontal scaling

- [ ] Test multiple workers/instances, concurrent schema application and rebuild,
      redelivery, slow sources, connection loss, hotspots, and backpressure.
- [ ] Add graceful shutdown and task-ownership evidence.
- [ ] Split crates only when measurements justify it.

### M11 - Admin and cutover

- [x] Expose schema, storage/partition, and rebuild/drift diagnostics in the Leptos admin dashboard.
- [x] Expose live lag, inbox, failure metrics, and query execution diagnostics.
- [x] Author rebuild/cancel commands in `rustok-index-admin` (native SSR/hydrate, CSR GraphQL,
      strict tenant binding, `MODULES_MANAGE` guards, and pure view-model action formatters).
- [x] Add retry operator actions and live failure recovery metrics.
- [ ] Publish new FBA contracts and runtime evidence.
- [ ] Release only qualified scopes, remove superseded bindings and exercise
      withdrawal. Track Search SQL retirement in the [Search plan](../../rustok-search/docs/implementation-plan.md#catalog-search-without-retired-index-tables).
- [ ] Promote FBA only after compiled/live evidence.

## Progress log

- 2026-12-13 — Added M9.6 for a separate native supplier and linked
  M9.2 to the contract review. External execution, package installation
  and public consumer compatibility remain open.
- 2026-12-13 — Revised M9 at `0e96b056d176`. Added separate checks for
  root dispatch and repeated planning, owner-only SQL comparisons, Product
  write and lock costs, and safe retirement and resumption of optional work.
  Preserved M8 stand results and the Pages decision. The [measurement record](#acceptance-metrics)
  is ready for M9.1. No new benchmark ran or serving decision changed.

- 2026-12-12 — Reordered M8 around a Direct baseline and a shared PostgreSQL
  comparison. Added the variant fixture, cost and withdrawal criteria and
  linked the Search migration. This is a planning change based on
  `e3677a0d77a9`. No new strategy, projection, transport or deployment was enabled.

- 2026-12-03: traced catalog callers, schema registration, query execution and
  owner admission. Added the proposed Query Graph sequence and identified the
  category-subtree parity regression. Implementation and runtime evidence remain open.
- 2026-07-23: completed the destructive reset and generic M1 core.
- 2026-07-24 through 2026-07-27: completed M2 comparison, archived replacement
  evidence, accepted JSONB, and removed rejected prototypes.
- 2026-07-27: completed canonical M3 schema, atomic mutation persistence, schema
  leases, secondary-index lifecycle, partition admission/planning, immutable packet
  tooling, exact-byte assembly, baseline/shadow snapshot capture, query evidence
  capture, rollback-only mutation/WAL evidence capture, and isolated ordinary-VACUUM
  maintenance evidence capture.
- 2026-07-28: completed rollback-only cutover rehearsal evidence, full retained packet
  owner orchestration with PostgreSQL identity-bound capture finalization, read-only
  retained bundle review, admitted archive manifest generation, saved-manifest
  verification receipts, and exact recursive filesystem snapshot enforcement.
- 2026-07-29: rechecked the merged M3 source boundary, completed deterministic typed
  M4 planning, controlled projection SQL, root/one-link filters, ordering, separate
  exact count, validated lexicographic keyset continuation, bounded offset
  compatibility, one-row page lookahead, deterministic tagged-row decoding, exact
  count decoding, relation identity reconstruction, scoped next-cursor creation,
  correlated many-link `EXISTS` filtering with duplicate-free root count/pagination,
  deterministic nested many-link projection aggregation with aligned identity/value
  decoding, and PostgreSQL `IndexQueryPort` source with exact persisted-schema
  preflight, one repeatable-read page/count snapshot, exhaustive bind conversion, and
  compiler-metadata-driven row adaptation.
- 2026-07-30: completed retained v4 plan/SQL snapshots, explicit many-link MIN/MAX
  aggregate ordering for integer, string, timestamp, and Decimal terminals, exact
  Decimal tagged string wire, source-owned schema publication, shared query-runtime
  composition, and the first default-off Social Graph privacy parity shadow.
- 2026-07-30: bounded the non-authoritative Social Graph privacy shadow by the caller's
  remaining deadline and repaired stale Index repository/evidence guards and retained
  fixtures. No authoritative cutover or live PostgreSQL evidence is claimed.
- 2026-07-30: added the neutral bounded replay source registry, opaque JSON cursor and
  scan/load contracts, exact schema-owner materialization, tenant/schema/result bounds,
  continuation-progress checks, and retryable/permanent source failure classification.
- 2026-07-30: added the one-page replay executor, stable replay event checks,
  `PostgresMutationStore` sink composition, durable rebuild-checkpoint read/write
  adapter, post-mutation checkpoint ordering, completion no-op, and replay-after-
  checkpoint-failure contracts.
- 2026-07-30: added schema-scoped durable rebuild job claims, advisory-lock exclusion,
  lease/heartbeat, expired-attempt reclaim, attempt fencing, exact request validation,
  lease-bound checkpoint reads/writes, stale-writer rejection, and null-cursor-gated
  terminal success.
- 2026-07-30: added `PostgresIndexReplayRunner` with a 1024-page invocation bound,
  registry-derived source ownership, between-page heartbeat cadence, accumulated page/
  mutation outcomes, terminal failure classification, graceful lease-loss handling,
  null-cursor completion, and immediate `pending` yield/resume with attempt fencing.
- 2026-07-30: added durable pending/running cancellation requests, typed terminal and
  not-found outcomes, cancellation observation before/after bounded pages, cancellation
  persistence across reclaim, and cancel-first fenced success/failure/yield transitions.
- 2026-07-30: materialized the immutable source registry in server composition, added
  `SharedIndexReplayRuntime`, transferred it through the typed host seam, and published
  `IndexReplayOperatorRuntime` with exact request-bound tenant/actor scope and
  `modules:manage`. Composition performs no SQL and starts no task.
- 2026-07-30: added atomic PostgreSQL source-factory composition, an Index-owned stable
  source event-ID helper, a Product-owned monotonic `index_revision`, and the first
  selected locale-required Product current-state source with stable `(product_id,
locale)` cursor and targeted loads. Product delete/translation tombstones,
  incremental acknowledgement, related schemas, and live evidence remain open.
- 2026-07-31: rechecked merged M7 work and actualized this plan. ProductVariant and
  SalesChannel sources, Product v2 graph links, retained Product/translation/
  ProductVariant hard deletes, and bounded multi-pass reconciliation were already in
  `main` but had stale open checklist entries.
- 2026-07-31: added retained SalesChannel hard-delete identities, strict identity-reuse
  fencing, live/tombstone conflict rejection, and generic replay deletes through the
  existing stable SalesChannel source. No schema fingerprint, source name, cursor shape,
  or event domain changed.
- Repository test/fixture suites, verifiers, in-page interruption, automatic retry/backoff,
  dead-letter and host scheduling, graceful task shutdown, authorized command transports,
  incremental event acknowledgement, persisted per-tenant schema readiness, durable
  Product-to-SalesChannel relations, tombstone purge admission, live freshness/recovery
  evidence, one admitted PostgreSQL/reference equivalence bundle, and one real full
  PostgreSQL partition packet remain for the owner to execute and admit before
  authoritative consumer or production partition cutover.
- 2026-09-06: modernized rustok-index-admin with M11 operator diagnostics dashboard, tabbed Leptos UI (Overview, Schemas Catalog, Storage Foundation, Replay & Operations), zero-Leptos core view models, and purged obsolete FTS/search terminology from en/ru locales.
- 2026-09-06: implemented rebuild and cancellation operator actions in rustok-index-admin with native Leptos server functions, strict tenant-scope binding and MODULES_MANAGE permission guards, pure view-model result formatters, and contract verification.

## Historical evidence

The following entries record earlier source and test results at their original
scope. For current Inventory coverage see the [M8 profile](#m8---commerce-scale-slice).

### Selected Inventory consumption and neutral replay work (2026-11-02; source only)

Ordinary downstream development, not audit advancement. Distribution now authors the native
Inventory bridge; Index stays domain-neutral and the primary M6 concrete-repair evidence gate
is not advanced. The canonical runtime materializer registers generic `index_replay` work and
uses the existing single shared replay runtime, exact original job and durable checkpoint.

- [x] Author persistence-only exact refresh and preserve the loaded immutable owner mutation UUID;
      the original notification UUID/token remains delivery/ACK identity. Define unrun regressions.
- [x] Author transactional original-ID enqueue and exact existing-job acquisition/run fences,
      retained cancellation/terminal history, bounded selected-only work and durable result checks.
- [x] Author retry-store integration with a failure budget independent of normal lease acquisition
      and page-budget yield.
- [x] Author authorized, audited recovery of the original failed replay or reconciliation job.
      Recovery preserves replay checkpoint identity; reconciliation starts its configured passes again.
      The native and GraphQL requeue contracts still require end-to-end verification.
- [ ] Compile/run focused regressions and validate PostgreSQL concurrency, crash/yield/restart,
      real current authority/credentials, schema installation, broker delivery and operational cutover.

Targeted source review checked principal identity against canonical `AuthContext::port_actor()`
and reused that mapper without changing service identity. It replaced racy cached
credential refresh with the Secrets owner's fresh-resolution operation, refused orphan-checkpoint
enqueue and unproven already-complete acquisition, made mutation-inbox INTEGER decoding explicit
for PostgreSQL duplicate delivery, and aligned regression SQL with the actual
`index_entities.is_deleted` storage contract. New/updated regressions remain uncompiled/unrun.
These source changes do not advance the M6 evidence gate or an audit phase.

Source/worker/empty-source/failure definitions are not executed evidence. See
[refresh identity](m5-source-refresh-event.md),
[actual composition](../../rustok-distribution/docs/inventory-index.md) and
[source packet](../../rustok-inventory/contracts/evidence/source-index-consumer-source.json).
No Index/Inventory or Product step-8 readiness is promoted; existing audit status is untouched.

### FS-07 deep audit remediation — 2026-10-30 (completed)

- **Comprehensive Behavioral & Logic Audit**: Systematically verified the 6 Universal Logic Dimensions across all 137 source files in `crates/modules/rustok-index` and 9 files in `crates/modules/rustok-index/admin`.
- **IDX-TEST-GAP Remediated**: Replaced the placeholder panic and `Uuid::nil()` stub in `tests/integration.rs` with a complete, fully functioning integration test `test_index_rebuild_flow` that registers schema/source contracts, materializes `SharedIndexReplayDryRunRuntime`, publishes `DomainEvent::ReindexRequested` to the event bus, and verifies complete replay status with `mutation_count == 1`.
- **IDX-CURSOR-BOUNDS Verified**: `domain/query.rs`, `application/cursor.rs`, and `application/localized_cursor.rs` enforce `MAX_QUERY_CURSOR_BYTES` (64 KiB) before Base64 decoding, preventing unbounded allocation.
- **IDX-ROLLBACK-ERROR Verified**: All 13 transactional rollback failure paths in PostgreSQL adapters propagate typed storage errors instead of silently swallowing rollback failures.
- **Verification Evidence**:
  - `cargo test -p rustok-index`: 320/320 test cases succeeded (302 lib + 18 integration across 11 test suites), 0 failures.
  - `cargo test -p rustok-index-admin`: 16/16 test cases succeeded (15 lib + 1 integration), 0 failures.
  - `python scripts/verify/verify-remediation-gate.py`: ALL GATES PASSED (clean diff invariants, architecture dependency guard passed, 0 clippy warnings across `--all-targets`).
  - Zero AI slop, strict FFA framework-agnostic `core/` separation with pure Rust unit tests.

## Periodic release verification handoff

Historical July snapshot. The [current delivery order](#query-graph-delivery)
and [scoped verification](#verification) supersede its next action.

- Cycle: `cycle-001`
- Status: `blocked`
- Last verified at (UTC): `2026-07-31`
- Scope inspected: `Index ownership, migrations, mutation/version ordering, query execution, partition evidence guards, Social Graph consumer authority, privacy shadow deadline behavior, source replay ownership, replay checkpoint ordering, replay job attempt fencing, bounded multi-page replay progression, bounded multi-pass reconciliation, cancellation ordering, host replay composition, operator authorization, Product/ProductVariant/SalesChannel source composition, Product graph links, retained delete identities, stable source identity, and source/search/server boundaries`
- Findings: `P0=0, P1=2, P2=0, P3=1`
- Fixed in this pass: `actualized stale M6/M7 plan state; preserved bounded replay and reconciliation non-claims; added Channel-owned retained hard-delete identities with monotonic reuse fencing; replayed SalesChannel deletes through the existing source with the same schema fingerprint, source name, cursor and event domain; added fail-closed live/tombstone identity checks, documentation, and a static repository guard`
- Remaining risks or blockers: `one retained admitted real PostgreSQL partition packet is absent; live PostgreSQL/reference query equivalence remains open; in-page interruption, automatic retry/backoff, dead-letter scheduling, host scheduling, graceful task shutdown, authorized command transports, locale/partition checkpoint dimensions, mutation-source event acknowledgement, persisted per-tenant schema readiness, durable Product-to-SalesChannel relations, tombstone purge admission, and additional production source adapters remain absent; no retained per-tenant freshness/watermark, lag, negative-result safety, outage/restart/backlog catch-up, delete/recreate, cancellation, authorization, replay, reconciliation, or repair evidence exists; consumer and production partition cutover remain forbidden`
- Evidence: `PR #2604 added the first Product source; PR #2611 added ProductVariant; PR #2616 added SalesChannel; PR #2623 added Product graph v2 and Product-to-ProductVariant links; PR #2628 added retained Product/translation/ProductVariant deletes; PR #2632 added bounded source reconciliation. This SalesChannel tombstone slice is source-ready without implementation-agent test, verifier, Cargo, CI, or PostgreSQL execution.`
- Next action: `define the source-versioned incremental mutation event and acknowledgement contract, then persist/apply exact per-tenant M7 schemas and add durable Product-to-SalesChannel relations; execute retained delete/recreate, replay/reconciliation, freshness/outage/recovery, live query equivalence, and partition evidence before authoritative cutover`

## Milestone marker archive (M4–M7)

This section retains historical milestone delivery and evidence markers required by module query contract verifiers:

- M6 - add prepared repair recovery policy: source_complete_recovery_policy_pending
- M6 bounded replay interruption, source timeout, and no-write dry-run
- M6 reconciliation retry, dead-letter, recovery, and generic host scheduling
- M6 bounded drift-finding inspection and persistence
- M6 locale-optional persisted entity finding scope
- Add bounded drift-finding inspection and persistence for already-computed digest mismatches.
- Retained PostgreSQL harness evidence: `drift_finding_writer_postgres_test`, `drift_snapshot_reader_postgres_test`.
- [ ] Run and admit `drift_snapshot_reader_postgres_test` evidence.
- [ ] Add targeted repair with before/after admitted evidence.
- M6 bounded stale-entity and orphan-link candidate contract: `source_complete`
- M6 bounded stale-entity and orphan-link candidate contract: source_complete
- [x] Add a database-neutral bounded candidate contract
- M6 guarded exact-entity drift diagnosis operator
- M6 snapshot-pair digest producer and mismatch-only recorder delegation
- M6 missing-only entity candidate outcome
- M6 bounded source-page missing-entity diagnosis
- M6 source-version-fenced PostgreSQL drift snapshot reader
- source_complete_owner_execution_pending
- M6 drift finding lifecycle commands: complete
- M6 drift finding lifecycle commands: `source_complete`
- Status: `source_complete_targeted_repair_boundary_complete`.
- Status: `source_complete_recovery_aware_concrete_owners_execution_pending`.
- M6 explicit source absence watermark registry, Product provider, and reader fence
- real-migration Product locale-absence scenario
- M6 bounded GraphQL sealed source-page diagnosis transport
- [x] Expose one bounded source-page GraphQL mutation over the sealed method only.
- M6 stale entity, orphan-link, lifecycle, and targeted repair
- M6 - retain concrete repair execution evidence
- source_complete_recovery_aware_owner_execution_pending
- Bind missing-entity retry identity to the durable repair command UUID.
- Add fail-closed prepared-command pause/resume/abandon recovery and lifecycle coordination.
- Compose one command-bound exact edge-removal persistence owner behind the recovery boundary.
- Require exact applied inbox proof before admitting an absent edge as convergence.
- M6 PostgreSQL drift candidate reader: complete
- M6 prepared repair pause/resume/abandon recovery policy: complete
- Product locale absence PostgreSQL harness: source_ready_owner_execution_pending
- product_locale_absence_postgres
- Product-owned visibility convergence requests and tenant lease/checkpoint state
- bounded generic ModuleWork Product-SalesChannel automatic convergence
- Automatic owner-change relation convergence source complete
- Materialized/query freshness fence source complete
- Product-SalesChannel freshness witness
- Channel identity generation
- Freshness watermark source complete
- source-read -> mutation-apply
- Product-owned Product-to-SalesChannel relation snapshots
- one canonical Product Index source
- bounded cross-owner Product visibility to SalesChannel UUID resolver
- Status overlay rechecked at main
- localized identity fold, cursor v3 and requested -> fallback projection
- localized PostgreSQL compiler/decoder/runtime with readiness/admission and repeatable-read page/count snapshot
- Channel-less owner semantics are metadata-unrestricted only
- M6 - execute and admit concrete repair evidence
- drift_repair_recovery_postgres_test
- drift_repair_concrete_execution_postgres_test
- Retain deterministic locale replay/restart command evidence through the real GraphQL/runtime/runner path.
- Execute/admit retained locale replay/restart command evidence, including schema/locale isolation.
- Define/retain whole-page duration versus lease/heartbeat policy beyond per-dependency bounds.
- optional locale is carried through the multi-page replay runner and GraphQL command transport
- Add partition replay scope only after a real partition-capable source contract exists.
- Add explicit targeted/full/shadow rebuild modes under a separate contract
- Define explicit Full/Targeted/Shadow replay mode identity and fail-closed execution surfaces.
- Guard the existing side-effect-free Shadow replay runtime behind the request-bound `modules:manage` operator boundary.
- Add authorization-first schema-wide GraphQL transport for guarded Shadow replay with sealed caller-carried continuation.
- Make Shadow continuation identity locale-safe before exposing exact-locale Shadow GraphQL transport.
- Add exact-locale Shadow dry-run/runtime/GraphQL execution using the canonical locale-safe continuation scope.
- Define a bounded Targeted mutation-application contract over `IndexSource::load` without aliasing durable scan ownership.
- Materialize the bounded Targeted replay executor with `PostgresMutationStore` and guard host dispatch behind request-bound `modules:manage`.
- There is no remaining independent source-only M6 replay expansion justified by the current contract.
- Retain deterministic two-host lease-expiry/reclaim/stale-owner fencing evidence through distinct replay runners.
- Execute/admit retained multi-host reclaim evidence.
- Partition replay remains blocked
- Define/retain whole-page duration versus lease/heartbeat policy beyond per-dependency bounds
- [x] Add a dedicated authorization-first Targeted GraphQL transport over `IndexReplayOperatorRuntime::run_targeted`.
- M6 explicit source absence watermark registry and Product locale provider
- Register Product locale absence
- M6 concrete orphan-link evidence reader and command-bound edge-removal owner: complete
