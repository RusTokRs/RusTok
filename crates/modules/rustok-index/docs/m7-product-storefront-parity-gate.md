# M7 Product Storefront Index parity gate

Status: `budgeted_timeout_evidence_source_complete_execution_pending`.

## Current boundary

Mounted Storefront remains owner-native through the typed Product catalog read port. No Index traffic
switch is part of this state.

The Distribution shadow adapter and comparator are compiled under `cfg(test)`.
The adapter now asks Product for its current structural category subtree and uses the
whole set in the shadow query. An empty subtree produces no matches. Missing owner
capability or a set beyond the Index query budget leaves the owner result intact; the
set is never truncated. The retained PostgreSQL category fixture exercises Product
and Index on descendant, sibling, deleted and unknown categories and reparenting
through a controlled Taxonomy provider. It passed on isolated PostgreSQL 16.13. Complete
card and facet parity and concurrent-owner consistency are still open.
Matching identities, count and next-page presence alone cannot establish complete
card parity. Track the [category regression and full comparison](implementation-plan.md#first-change-under-the-current-decision)
before admitting a serving shape. Eligibility below refers to comparison.

Current-key Storefront core, EAV, collation and materialized-freshness packets passed on isolated
PostgreSQL 16.13. This is not production admission or end-to-end delivery evidence.

## Request-shape policy — source complete

- trusted non-empty public channel slug + non-nil UUID is Index-eligible;
- channel-less requests remain typed owner-native on Product key `4`;
- owner-valid offsets through `10_000` are Index-eligible;
- deeper valid pages remain typed owner-native;
- no visibility sentinel, page clamp, cursor rewrite or Product key-5 approximation is used.

## Post-page Product projection — source complete

Raw `projected` remains the generic Index page used for identity/order/count/page evidence.
`public_projected` derives Product title/handle placeholders only after raw page completion.
`tag_hydration` is Product-owned, bounded to the selected page identities, and preserves Taxonomy
requested->fallback/canonical-key semantics plus legacy `metadata.tags` fallback.

These layers remain separate; post-page errors cannot replace the authoritative owner result or mutate the raw
Index page.

The PostgreSQL packet exposes a full-card mismatch when a product has only a third
locale: Product selects the lexically first available translation, while the Index
localized fold projects null and the shadow public adapter supplies placeholders.
Matching identities, totals and page boundaries do not qualify this result for
serving. Keep the owner authoritative until the translation fallback is covered
by a Product-owned projection with verified parity.

## Serving-budget policy and timeout enforcement — source complete

`PortContext.deadline_ms` is the original duration budget, not remaining time. The eligibility classifier
therefore requires a host-measured post-owner `remaining_ms`, a configured positive Index/tag phase budget,
safety margin and selected tag capability. Missing/inconsistent/insufficient budget remains owner-native.

`ProductStorefrontIndexBudgetedProjectionExecutor` is a separate **post-owner, non-serving** adapter. It accepts
the already-successful `StorefrontProductList` and only an `Eligible` decision; it does not repeat the owner
read.

For an eligible handoff it:

1. sets projected phase `PortContext.deadline_ms` to the admitted Index budget;
2. applies an outer `tokio::time::timeout` to raw projected Index/EAV execution;
3. applies Product public placeholders only after a successful raw page;
4. sets Product tag phase `PortContext.deadline_ms` to the admitted tag budget;
5. applies an outer `tokio::time::timeout` to Product-owned tag hydration;
6. keeps timeout/error outcomes separate while preserving the authoritative owner page.

The ordinary `ProductStorefrontIndexShadowExecutor::execute` remains the unbudgeted owner-first evidence path.
It implements the crate-private `ProductStorefrontIndexProjectionPhases` seam consumed by the budgeted adapter.
Mounted Storefront references neither budget policy nor budgeted execution.

## Deterministic timeout evidence — source complete, execution pending

The retained storage-free packet exercises the real budgeted executor through fake implementations of only the
post-owner phase seam. It covers:

- non-eligible decisions starting no projected/tag work;
- projected timeout preserving the authoritative owner result and skipping enrichment;
- projected error skipping public/tag enrichment;
- tag timeout preserving successful raw/public pages and comparison;
- admitted phase `deadline_ms` values reaching both phase boundaries;
- a fast eligible path preserving Product identity/exact-count/page semantics, public placeholders and Product
  tag projection.

Never-completing phases use `std::future::pending`; timeout cancellation is still performed by the production
`tokio::time::timeout` wrapper. The packet has not been executed by the implementation agent and therefore is
not admitted runtime/latency evidence yet.

## Current Product key-4 promotion — PostgreSQL packet source complete, execution pending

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
`verify-index-product-current-schema-promotion-postgres-packet.mjs`. The packet has not been executed by the
implementation agent and does not claim a real tenant promotion.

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

1. Maintainer-execute/admit the deterministic budgeted timeout packet and record acceptable latency/cancellation
   behavior for the selected runtime profile.
2. Maintainer-execute/admit the Product key4 promotion/restart PostgreSQL packet.
3. Maintainer execution/review of Storefront core/EAV/collation and actualized retained Product packets.
4. Verify literal matching, case folding and collation on each deployment. Exclude mismatched shapes.
5. Stale locale/readiness/admission/restart evidence outside the focused promotion packet remains maintainer-run.
6. Any serving router must preserve channel-less/deep-page owner-native branches and traffic switch remains last.

## Next source boundary

Do not move mounted Storefront traffic from source inspection alone. The focused promotion/restart packet is now
retained in source; further authoritative serving composition depends on maintainer execution/admission of that
packet, timeout evidence, Storefront parity/collation and stale-readiness evidence. Source fixes should respond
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

No Rust tests, Node verifiers, Cargo checks, formatting, migrations, PostgreSQL scenarios, workflows, CI, or
`git diff --check` were executed by the implementation agent.
