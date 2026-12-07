# M7 Product Storefront Index parity gate

Status: `local_evidence_passed_serving_admission_pending`.

## Current boundary

Mounted Storefront remains owner-native through the typed Product catalog read port. No Index traffic
switch is part of this state.

The Distribution shadow adapter and comparator are compiled under `cfg(test)`.
The adapter now asks Product for its current structural category subtree and uses the
whole set in the shadow query. An empty subtree produces no matches. Missing owner
capability or a set beyond the Index query budget leaves the owner result intact; the
set is never truncated. The retained PostgreSQL category fixture exercises Product
and Index on descendant, sibling, deleted and unknown categories and reparenting
through a controlled Taxonomy provider. It passed on isolated PostgreSQL 16.13. A shared
owner/Index snapshot and production serving admission are still open.
Matching identities, count and next-page presence alone cannot establish complete
card parity. Track the [category regression and full comparison](implementation-plan.md#first-change-under-the-current-decision)
before admitting a serving shape. Eligibility below refers to comparison.

Current-key Storefront core, EAV, collation and materialized-freshness packets passed on isolated
PostgreSQL 16.13. The same isolated run passed Product/Channel convergence, identity
transitions, linked target availability/recreation/replay checkpoint redelivery, locale
absence and key4 promotion (15 PostgreSQL tests across the retained packets). Replay
checkpoint redelivery uses the attached Index source; this is not broker delivery,
production admission or a full serving-readiness claim.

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

The Product shadow explicitly opts into `FirstAdmittedLocale` for title and handle:
requested locale, configured fallback, then the deterministic first admitted locale
in binary lexical order. It uses the same owner-freshness admission as the existing
Index fold, without a second query or Product runtime lookup. The generic default still returns
null when neither preferred row is admitted. `TranslationNotCovered` still rejects
unresolved/null public fields rather than manufacturing placeholders.

The retained fixture compares all covered scalar card fields and Product-owned tag
hydration against the authoritative page. It exercises two non-preferred locales,
the unchanged generic default, and delayed removal of the previously selected locale.
The updated Storefront core, EAV, collation and materialized-freshness packets passed
on isolated PostgreSQL 16.13.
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

Product-owned EAV resolution supplies neutral typed term expressions; missing option identities remain
bind-free `Never`. Current Product Index remains one 15-field schema on routing key `4`.

## Remaining fail-closed parity/evidence gates

1. Verify latency/cancellation against the selected runtime profile.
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
