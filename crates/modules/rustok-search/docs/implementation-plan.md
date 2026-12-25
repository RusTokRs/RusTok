# rustok-search implementation plan

## Projection page admission (pass 1)

At base `3dc6146621`, CodeGraph `explore SearchProjectionDriver rebuild_tenant
refresh_entity_and_children SearchProjectionPage` and exact `callers
rebuild_tenant` traced 11 links through ingestion/reindex, toggle owner scope,
Forum owner checkpoints and reconciliation, Product reconciliation, and owner
fixture; 52 graph callers refer to the portable projection page DTO.
`refresh_entity_and_children` has the ingestion caller. The accepted
[projection ownership ADR](../../../../DECISIONS/2026-10-25-search-projection-driver-ownership.md)
requires bounded advancing source pages and atomic scope replacement. The old
check caught only a repeated immediately preceding cursor, so a source could
cycle `a, b, a` indefinitely in the Search scope transaction. It also checked
child order one ID at a time, allowing earlier child replacements before a
malformed late ID or oversized page was detected.

The portable page validates requested limit, response count and nonempty
opaque continuation of at most 8 KiB. Empty/sparse pages may still advance.
The driver rejects any repeated cursor in the rebuild and explicitly rolls
back before reporting a failed replacement; the live scope is never deleted
before every page succeeds. The entire child page is checked for size,
non-nil unique strictly increasing IDs before any child mutation on that page.
Parent/child refresh remains repeatable, not an atomic multi-owner write.
No visibility or transport behavior is changed. A legacy source's pool-based
fallback and whole-rebuild deadline remain separate contract questions; the
`embedded` feature's SeaORM dependency remains the strict layout blocker.

Portable regression tests passed 3/3 (bounded document and sparse cursor
pages, malformed child pages), and Search driver unit tests passed 2/2.
The existing `postgres_content_projector_and_product_driver_preserve_module_local_rows`
fixture passed 1/1 in a freshly initialized isolated PostgreSQL 16.13 cluster:
a cyclic source returned a typed rejection before replacement, retained the
former Product/source rows and released its connection/transaction. The
cluster was stopped and its own temporary directory removed. The driver
also now uses its existing staging table constant for creation, insertion
and final read, preserving identical SQL and avoiding a drifted identifier.
Refreshed CodeGraph (11,578 files; 1,067,320 edges with no reference warnings
before the final constant-only edit) traced `callers SearchProjectionPage::validate_bounds`,
`callers validate_projection_child_page`, `callers advance_projection_cursor`
and `callees SearchProjectionDriver::rebuild_tenant` / `refresh_entity_and_children`:
new validators are on the actual selected driver paths. Scoped Forum guard
Search markers now match; historical missing Forum files/other markers still
fail outside this change and are kept visible. Both strict scoped remediation
gates passed, including a pre-existing Clippy test-placement issue fixed by
moving its test module without suppressions. The final owner tests and isolated
PostgreSQL fixture passed again after that move; CodeGraph status remains
current. No production or full Search layout claim.

## Separate portable and native Search registration (pass 2)

On base `3f88016b46`, CodeGraph returned 74 callers and 23 implementations
of `SearchProjectionSource`; `SearchProjectionSourceFactory` had 22 callers
and 175 impact symbols. The native registry, source factory and consistency
ports previously shared a package with portable request/response types and an
optional SeaORM/Core feature. Apply the established owner-local embedded
support-package pattern: `rustok-search-embedded` owns native registration,
co-located transaction types and consistency projections; `rustok-search-ports`
contains only storage-free data and ranked query contracts in every feature
profile. The new native package does not link the Search runtime. Eighteen
manifests (17 native packages plus the server test fixture) select the same
bridge explicitly; the generator, independent supplier, CI paths and source
verifiers follow that single source definition. Nothing opens a new database,
changes the projection lifecycle, or deploys a new module.

Source review also found that a registered factory could return a different
`source_module()` and the projection driver would validate and delete within
that unrelated scope. Both registry materialization paths now reject any
provider whose identity differs from the registered canonical source, before
it can reach the driver. The ordinary matching provider remains available;
registration normalization and duplicate checks remain intact. The new native
fixture verifies both standalone and hosted matching/mismatched providers.

Refreshed complete CodeGraph (11,596 files; 1,070,530 edges) returns 76 callers,
24 direct implementations including the new fixture, 22 factory callers and
178 affected factory symbols. Locked all-feature portable Cargo trees contain
no Core/SeaORM/embedded bridge; the native tree contains no Search engine.
The strict Search layout passes, 3 portable tests, 2 projection-driver tests,
20 audience-security tests and 17 Product named Search source mutations passed;
Search audience source checks passed. The native registry regression passed
(1/1) with `cargo test --locked --offline -p rustok-search-embedded --lib`.
The selected server/distribution library compilation without Docs passed:
`cargo check --locked --offline -p rustok-server --lib --no-default-features
--features mod-product,mod-blog,mod-forum,mod-pages,mod-party,mod-billing,mod-calendar,mod-calls,mod-deal,mod-finance,mod-tasks`.
Two existing unused Flex admission warnings remain. The historical Forum
source guard's unrelated missing files and markers remain open. Docs' missing
locked crates were retrieved from the configured registry and its isolated
`cargo check --locked -p rustok-docs --lib` passed. The staged diff invariants
and architecture guard passed; direct `cargo clippy --locked --offline -p
rustok-search-embedded --all-targets -- -D warnings` passed on the merged code.
Generated scaffold backend tests passed 13/13 (`cargo test --locked --offline
-p xtask scaffold::backend::tests`). Server metrics fixture source was migrated,
but the server test target was not built in the selected library check.
The change was included in the parallel local commit `a749c34a7d` and merged
into `cc62ee37ac`; those owner/contract files are unchanged between revisions. No remote transport,
live deployment or whole-rebuild deadline is claimed.


## Catalog search without retired Index tables

**Query rewrite source-only, 2026-12-16; runtime gate open.** A clean
[database](../../../../docs/architecture/database.md#indexread-side-tables) has
neither `index_product_categories` nor `index_product_attribute_values`.
[PostgreSQL Search](../src/pg_engine.rs) now reads Product category memberships,
attribute filters, dynamic facets and sort keys from owner-projected
`search_documents.facets`. Missing or malformed facet arrays fail closed;
the Product repair worker detects incomplete documents and rebuilds them through
the registered owner source. Cargo/PostgreSQL execution is unavailable here:
no compilation, clean-schema query, channel/locale parity, transport parity or
existing-tenant backfill is confirmed. The cutover remains unverified.

This migration can proceed alongside the [Index join comparison](../../rustok-index/docs/implementation-plan.md#shared-postgresql-joins).
Product defines public catalog facts. Search owns the [projection transaction](../../../../DECISIONS/2026-10-25-search-projection-driver-ownership.md),
ranked results, sort keys and facets. Keep [audience checks](../../../../DECISIONS/2026-10-25-search-audience-declared-corpus.md)
authoritative on every request. No Query Graph strategy can restore the retired tables.

| Work in sequence | Why it matters | Exit evidence |
| --- | --- | --- |
| Reproduce a product hit on fresh PostgreSQL | Empty results miss the automatic facet path. | Capture category, attribute, ranked facet and attribute sort behavior independently, including the initial failure. |
| Define bounded Product reads | A primary category and filter terms alone omit other memberships, bucket labels and numeric order. | Owner fixtures cover supported category assignments, effective flags, detached values, channel scope and localized labels. Record unsupported virtual rules explicitly. |
| Populate Search documents | Ranked filtering must work without runtime SQL against another module's storage. | Full rebuild and incremental refresh produce identical eligible documents after changes and deletes. |
| Replace all query paths together | Results, counts and facets must use the same eligible set. | Query builder now reads owner facets; clean-schema regression, transport parity, numeric sort and negative dependency checks still need PostgreSQL/test evidence. |

Product axis owner-read checkpoint (2026-12-15): Product now exposes
`CatalogService::project_search_variant_axes_in` for a bounded, explicit
channel/locale read of actual Variant tuples, source revisions and localized
option labels after current dictionary/effective-category filterability
admission. Complete tuple validation precedes visibility reduction. This is
only one building block for owner-backed documents; it is not yet wired into
SearchProjectionDriver, does not cover root attributes, all category
memberships, price/stock or channel overrides, and does not remove the retired
table references below. No public query or existing document writer changes,
and no runtime verification (Cargo unavailable).

Owner-read graph admission continuation (2026-12-15): reject missing,
archived or incompatible configured definitions instead of treating them as
non-filterable; reject empty SKU graphs and multiple no-axis defaults.
Validate actual canonical tuple uniqueness before filtering by effective
category policy. Distinct tuples with the same filterable subset remain
separate SKUs. Two focused unit regression definitions added; no Cargo or
PostgreSQL execution (local tools unavailable). Existing Product and Variant
events already refetch the parent through the direct projector; the neutral
driver still reserves the direct product keys and excludes those rows from
scope replacement. Do not register a second writer or switch the serving path
until the complete owner document contract, scope ownership and query cutover
are implemented together. Root attributes, memberships, price/stock and channel override parity are
source-wired; query-facet use is now implemented but remains unverified on
PostgreSQL. Channel-specific attribute values and locale admission parity remain open.

Owner document input continuation (2026-12-15): Product now exposes
`CatalogService::project_search_document_facts_in` with exact-locale title,
handle, description, vendor, metadata keywords, publication/timestamps,
canonical Product channel allowlist, actual axis facts and bounded direct
category IDs in the caller's repeatable-read transaction. Missing exact
translation returns no document; fallback locale is only used for option
labels. Both owner reads reuse the same actual-axis implementation. Direct
memberships combine the canonical primary category and explicit navigation/
collection assignments, deduplicate, require same tenant and live active
structural/collection categories, and ignore primary mirrors and virtual
assignments. The new `category_ids` also contains active, live structural/
collection ancestors returned by the strict transaction-bound Taxonomy owner
read; inactive, deleted and virtual ancestors are omitted. The shared 16-edge
Taxonomy depth bound and 10,000-identity bound fail closed, and cycles or missing
parent proofs are rejected. Virtual-rule evaluation, category/channel policy
parity and related-owner invalidation remain open.
A SQLite regression definition covers duplicate, inactive, deleted, virtual,
foreign and stale primary-mirror assignments; the pure Product category-ancestor assembly
regressions additionally cover shared parents, inactive/virtual ancestor
omission, missing proof, cycles and depth bounds. Unrun. Root attribute
terms/sort keys, channel-selected base prices and per-SKU stock/backorder facts
are now present in the owner read; full effective Pricing, per-SKU channel
visibility beyond stock/backorder, channel-specific overlays, document paging,
driver ownership transfer and retired Index SQL removal remain open. No serving route or document writer changed.

Owner root attribute continuation (2026-12-15): the document input now
includes typed root EAV values, effective filter/search/numeric-sort flags,
stable option IDs/codes, localized option labels and the existing facet-label
resolver. Shared owner row/option/locale readers are reused; active option
admission now requires same tenant and attribute in the shared option reader.
Disabled or out-of-form bindings cannot enter a categorized Product's Search
facts. Explicit false overrides win; no JSON or floating-point numeric
conversion. Localized Search text does not fall back to base display text.
Read bounds refuse over 1,000 attributes or 10,000 option assignments.
Two focused unit definitions cover flag overrides and raw scalar preservation;
uncompiled/unrun. Existing root list/facet query semantics and localized blank
edge cases still need parity reconciliation, as do full effective-form costs,
Pricing/Inventory, channel overlays and owner event invalidation. No query
switch, storage change, or runtime coverage claimed.

Owner commerce input continuation (2026-12-15): the document read now
uses the selected transaction-bound ProductPricingPort and ProductInventoryPort
for the actual SKU IDs from the same Product snapshot. Unscoped base prices
remain typed Decimal/currency pairs, with exact minor-unit validation, bounded
per-SKU cardinality and duplicate/foreign identity rejection. Channel Inventory
uses the selected public-channel operation and preserves signed values only
while validating and deriving per-SKU availability flags; raw inventory counts
are not projected. Missing stock proof remains distinct from explicit zero.
No fallback to Product's stored stock, no currency mixing, no absent-provider
success; errors propagate.
These are not effective channel/list prices, availability admission or sellability;
per-SKU channel overlays and selected effective Pricing remain open. Two focused
regression definitions cover SKU/currency correlation, signed/absent stock and
invalid provider responses. Cargo/rustc unavailable; tests and runtime unverified.
No new schema, dependency, adapter or active Search writer; existing query paths
and retired Index references remain unchanged.

Owner channel base price continuation (2026-12-15): Product Search
now reads selected channel base prices through the existing ProductPricingPort
in the caller transaction. The Pricing owner independently proves all requested
SKU/parent/tenant identities and resolves the supplied Channel identity before
reading its tenant-less rows. The existing storefront candidate and precedence
functions select exact-channel over neutral rows separately for every SKU and
currency; no product-wide minimum, unrelated channel, price list, region or
quantity tier. Bounded reads refuse overflow and ambiguous selected currency
rows. The document calls the result channel_base_prices instead of unscoped
base_prices. Missing capability is an explicit error. Two Pricing test definitions
cover per-SKU/currency selection and ambiguity; uncompiled/unrun. Full quote resolution, per-SKU channel visibility beyond stock/backorder,
event invalidation, driver cutover and Index query retirement remain open. No schema, dependencies or legacy adapter added.

Owner per-SKU channel availability continuation (2026-12-15):
the Product Search input now carries the Product-owned backorder decision from
each exact Variant and combines it with Inventory's public-channel stock
projection. It distinguishes proven stock identity, positive stock, backorder
permission and whether the SKU can be ordered. The calculation matches the
existing storefront rule (positive channel stock OR the Variant's continue
policy); a missing Inventory identity never falls back to unscoped stock.
Raw quantity counts are not included in Search facts. Focused source coverage
covers negative, zero, positive and missing stock under restrictive and
continue policies; uncompiled/unrun. This is owner input only: no Search
document writer, query/facet switch, event refresh or legacy Index retirement.

Product source handoff continuation (2026-12-16): the Product module
toggle branch is now a separate, well-formed match arm on main; a regression
definition pins the Product module slug to the registered `commerce` source
key, and operation labels distinguish Product scope rebuild from deletion.

The Product source already opts into replacing its legacy direct-projector
document keys. Wired that existing contract into both Search scope and entity
deletes: the Product/Commerce source may now remove its own legacy
`product:<uuid>:<locale>` rows during atomic replacement, while legacy Content
keys and all other direct rows remain protected. Added focused SQL-clause
regression definitions and updated the projection ownership ADR. Not compiled
or executed; no runtime cutover or PostgreSQL evidence claimed.

Product/Search continuation (2026-12-16): repaired the misplaced ingestion
reindex function declaration and hardened the registered Product source so
missing catalog runtime returns an External error on both standalone and
transaction-bound reads rather than a successful empty page/entity. Product
documents expose the primary category, category memberships and existing
normalized attribute terms in Search facets. Existing payload fields remain
unchanged. Added unavailable-runtime and facet-shape regression definitions;
compilation and tests are unverified. No serving-query switch or tenant rebuild
was performed. The single-writer handoff, channel/locale admission parity,
retired Index SQL replacement and clean-schema runtime checks remain open.

Product/Search owner-driver continuation (2026-12-16): Search's direct
Commerce SQL writer and Product fallback paths have been removed; Product is
written only by the registered `commerce` source through
`SearchProjectionDriver`. Product and Variant events refetch the parent
Product's current owner facts. ProductDeleted also refetches instead of blindly
deleting, so a delayed delete cannot erase a later republication. Taxonomy
CategoryCreated/Updated/Deleted events rebuild the Product owner scope, while
Product membership and Variant changes refresh the affected Product. Entity
deletion now uses the same per-tenant/source transaction lock as refresh and
rebuild. Product channel repair resolves the registered source and uses the
driver; its bounded sweep also finds legacy Product keys and incomplete
category/attribute/variant payload shapes. Static writer and source-contract
guards were updated. Cargo/PostgreSQL remain unavailable here: no compile,
test, tenant-wide rebuild or runtime convergence is claimed. The query engine
still references retired Index tables; no serving-query switch has occurred.

Product coverage checkpoint (2026-12-16): operator diagnostics compare
today's neutral public Product projection by exact tenant/entity/locale and
current owner document key. A legacy row is orphaned even if its Product and
locale still exist. An existing canonical row does not hide a legacy duplicate
at a page boundary. Nonpublic and restricted products do not count as missing
from this neutral corpus. This does not certify per-channel facts or permit the
serving-query switch. The Product module toggle resolves the `commerce`
storage source; toggling the separate Commerce module cannot mutate Product
documents. The identity/pagination and source replacement fixtures passed on
isolated PostgreSQL 18.7. No database was rebuilt outside the fixture.

Product-level boundary follow-up (2026-12-16): the current ranked
`attributeFilters` contract, automatic attribute facets and sorting admit
only owner Product values, not the Variant axis terms stored beside them.
This prevents matching independent SKU axes as if they belonged to the
Product. Channel overrides apply within the same Product-level scope.
The SQL portion of the UI guard now requires owner document facts and
rejects both retired table dependencies; frontend parity remains separate.

Embedded PostgreSQL evidence (2026-12-16): the Distribution test
`product_search_rebuild_and_events_use_real_catalog_facts` passed using real
Product, Taxonomy, Pricing, Inventory and the registered Search listener.
It covers a multi-page 18-copy tenant rebuild, category filtering, numeric
attribute ranges and ordering, pagination and Product facets without retired
tables, plus Variant notifications delivered twice/out of order, withdrawal
and republication. This is a fixture with direct listener delivery, not
mounted transport, real relay or deployed-tenant evidence.

Embedded same-SKU checkpoint (2026-12-16): the PostgreSQL ranked query
has a separate pre-admitted neutral Product axis filter. The Product
dictionary and effective primary category are admitted in the ranked
repeatable-read snapshot; a single localized Variant tuple supplies all
selected axes. Choices are OR within one axis and AND across axes. The
predicate applies to full-text and typo fallback before results, count,
pagination and existing Product facets. Noncanonical locale and channel-specific
requests are refused; scoped variant facets, live tuple freshness, SKU price
and stock predicates, and all public adapters remain open.

Embedded ranked axis facets (2026-12-16): an explicitly requested
`axis:<attribute-uuid>` facet evaluates its candidate option on the same
SKU as all retained axis selections. Product resolves the active option
dictionary and effective category scope in the ranked read snapshot.
The facet keeps root Product, audience, locale and text predicates and
counts distinct Product IDs before paging. An impossible full selection
can still expose exact-text alternatives for one axis. An embedded
request may ask for at most eight groups; each returns up to twenty
nonzero buckets, ordered by count then option UUID. Dictionary admission
refuses an over-budget scope instead of truncating it. No public adapter
or channel-specific selection is enabled.

Embedded axis freshness checkpoint (2026-12-16): the ranked operation
requires a bounded, host-authorized Product cohort. In its read snapshot the
Product owner checks current publication, exact locale and visibility,
returns the complete SKU revision set, and proves assignments for the
currently allowed requested axes. Search rejects missing/duplicate/stale
documents rather than reporting a partial exact total. A visibility
withdrawal is authoritative absence and cannot contribute even to a
self-excluded facet. The neutral route is still embedded only; named-channel
Product facts, including Inventory and Pricing, do not authorize serving
through that neutral projection. Broader candidate coverage and deployed
relay/rebuild evidence, current Channel audience and transport wiring remain
open.

The embedded Channel public module reader can check the request's exact
tenant/ID/slug, active state and live binding inside a caller-owned PostgreSQL
snapshot. This is a prerequisite for composing named-channel ranked reads,
not a change to how Search ranks or stores documents. Product can prepare
an internal copy keyed by tenant, Product, Channel UUID and exact locale
with the channel-selected commerce facts. These non-public copies are not
returned by the neutral driver, and the ordinary writer refuses them.
Do not substitute a Channel identity-only read, a persisted allowlist,
or neutral Inventory and Pricing facts for named-channel evidence.
Search now has private PostgreSQL storage and a bounded cohort replacement
for those copies. The dedicated scope write fence serializes same-scope
replacements; it is not a coverage signal. No neutral rows are imported
and no ordinary query reads the named tables. An authorized full channel/locale rebuild now replaces its snapshot and
enrolls the scope for a selected embedded event listener. Subject-local
root events reread the owners. This does not certify durable replay,
first-enrollment catch-up, broader owner invalidation, or ranked counts.

- [ ] Complete related-owner invalidation for Taxonomy category moves,
      activation/deletion and Product membership changes. Product now reads
      direct plus active ancestor category IDs. CatalogCategory lifecycle events
      now rebuild the Product scope; Product membership and Variant changes
      refresh the affected Product. Channel withdrawal without a Product event,
      complete locale/channel admission parity and replay convergence remain open.
      Product resolves schema and channel overrides, explicit false flags,
      localized values and typed numeric sort keys.
      Keep global and channel-specific values distinct. Publish only facts
      authorized for the public corpus.
- [ ] Verify the Product owner-only writer cutover and its event contract on
      PostgreSQL. The direct Commerce reads/writes have been removed from
      [projector_core.rs](../src/projector_core.rs); Product refresh, delete
      invalidation and tenant rebuild now use the registered owner source and
      shared scope lock. Preserve tenant, source, product and locale identity.
      Still prove channel withdrawal without a Product edit, locale changes,
      duplicate/out-of-order replay and removal followed by republication under
      real relay/restart conditions.
- [ ] Rebuild existing documents from current owners in bounded pages. Prove
      complete coverage and reconcile concurrent changes before serving the
      new fields. Keep missing coverage distinct from a legitimate empty set.
      Rehearse interruption and resumption. Do not recreate the obsolete tables.
- [ ] Switch category membership, attribute filters, automatic facets and
      attribute sorting in the same delivery. Exercise full-text and typo
      results, numeric ranges, ties, exact totals, mixed-source hits, hidden
      documents and pagination in one Search snapshot. Preserve the separate
      Product catalog facets operation and Forum category semantics.
- [x] Update the SQL portion of the [UI guard](../../../../scripts/verify/verify-search-ui-boundary.mjs)
      and its [negative fixtures](../../../../scripts/verify/verify-search-ui-boundary.test.mjs)
      to reject references to either retired table and require owner facts.
- [ ] Verify native and GraphQL requests, Leptos and Next storefronts and
      admin previews against the same data.
- [ ] Exercise a clean installation and a rebuilt installation with missing,
      stale and revoked inputs. Withdraw affected results and rebuild on
      coverage failure. Remove `query_time_index_sql_reads` from the
      [FBA registry](../contracts/search-fba-registry.json) and its verifier
      only after the corresponding evidence passes. Assess remaining ingestion,
      diagnostics and deployment dependencies separately before remote extraction.

## 2026-12-04 — Search invalidation signals

Search is a derived read model and an event consumer, not a second domain-event
source. Domain events wake ingestion; the handler re-reads the current owner
source and uses the Search-owned transactional driver to replace the affected
documents. Event payloads are not treated as the indexed document authority.

- [x] Ignore Blog draft-creation notifications: drafts are absent from the public
      corpus, and a create-and-publish command already emits
      BlogPostPublished in the same owner transaction. Consuming both events
      caused two identical entity refreshes; consuming the creation event for a
      draft caused a needless empty refresh.
- [x] Align Search operation telemetry with the actual Blog transition:
      publish/update are upserts; unpublish/archive/delete are deletions.
- Event-free polling is not a safe drop-in replacement. It requires each owner
  to expose a durable monotonic change feed, including tombstones and related
  owner invalidations. A timestamp scan of Blog posts alone would miss
  translation, taxonomy, channel, profile-privacy and hard-delete changes.
- Blog comment-count changes currently request reindex because the count is
  included in the public Blog Search payload. Removing that signal requires an
  explicit decision to remove the payload field (and reconcile existing
  documents); it must not be silently left stale.

## 2026-10-25 Phase 4 — Forum storefront legacy retirement

The specialized Forum storefront pipeline is gone; the generic declared-corpus path is the
only storefront Search path. No compatibility bridge remains.

- [x] Deleted `forum_storefront_execution.rs`, `forum_storefront_execution_public.rs`,
      `storefront_result_eligibility.rs`, `forum_document_filters.rs`,
      `forum_current_channel_filter.rs` and `graphql/forum_storefront.rs` from this crate,
      plus `transport/forum_graphql_adapter.rs` and
      `transport/forum_native_server_adapter.rs` from `rustok-search-storefront`. Module
      declarations, `pub use` re-exports, GraphQL schema wiring and storefront transport
      selection were pruned in the same change.
- [x] Removed `ExecuteForumStorefrontSearch`/`execute_forum_storefront_search`, the
      `forumStorefrontSearch` GraphQL operation, `StorefrontSearchResultEligibilityPort`
      (type, shared alias, resolver, candidate kind) and
      `MAX_FORUM_SEARCH_RESULT_CANDIDATES`. §14 of `AGENTS.md` forbids keeping a stub, and
      a `#[deprecated]` bridge over the same SPI is a stub with a comment.
- [x] `StorefrontSearchCategoryScopePort` lost its Forum name: it now declares
      `source_module()` and `expand_category_scope()`, and
      `resolve_storefront_search_category_ids` consults it only when the request scope is
      exactly that single module. A missing capability, or a scope naming any other
      module, keeps the caller's exact `category_ids` instead of failing the request —
      category scope is an enrichment, not an authorization decision.
- [x] The host Forum policy
      (`apps/server/src/services/forum_search_result_eligibility.rs`) implements
      `SearchAudiencePolicyPort` and nothing else; it owns status, category and
      topic/reply authorization and converts neutral `SearchCandidateDescriptor`s by
      entity type.
- [x] The five `apps/server/tests/forum_versioned_invalidation_*` integration tests were
      migrated to `execute_audience_eligible_search` with a locally composed
      `SearchAudienceRegistry`, not deleted and not re-pointed at a bridge.
- [x] `execute_audience_eligible_search` now takes its transport boundary as
      `StorefrontSearchAudienceContext` (registry, optional owner category-scope
      capability, auth, request context, transport). A caller can no longer forget one
      security input by miscounting positional arguments, and a future capability is a
      field instead of a sixth parameter.
- [x] Category scope became a real part of the generic path instead of a legacy-only
      feature: the executor consults it after the discovery preflight, uses the locale
      the request actually runs in (explicit query locale, else the host-resolved request
      locale) and never invents a default. An owner that resolves a requested root to no
      visible category short-circuits to an empty result — previously the empty
      `category_ids` fell through to "no category predicate", i.e. the whole corpus.
      `audience_security.rs` regression test:
      `category_scope_resolved_to_nothing_returns_empty_result`.
- [x] `FORUM_SEARCH_SOURCE_MODULE` moved out of `rustok-search` to its owner
      (`rustok_forum::FORUM_MODULE_SLUG`), so the engine crate exports no per-module named
      constant.
- [x] Nine `scripts/verify/verify-forum-search-*.mjs` guards that pinned the deleted
      surface were removed together with their contract JSONs; four contracts that
      described only the deleted pipeline were deleted as well; the survivors point at the
      generic owner and `verify-search-audience-classes.mjs`, and that verifier now fails
      when any retired file or symbol reappears, when a Forum Search contract names a
      missing path or a retired symbol, or when the category-scope capability loses its
      `source_module` gate.
- [x] Guards that pinned the same legacy markers were moved to the durable spelling:
      `verify-forum-anonymous-discovery`, the three LINK-FORUM-03 proofs, the two
      versioned-invalidation proofs (`deletion_acl_ordering`, `normal_delivery`), the
      rebuild scope-preservation guard (now pinning one projector instead of the retired
      `projector_legacy` name) and the projection-reconciliation status guard.

## Blog delivery diagnostics

[Ingestion](../src/ingestion.rs) matches Blog lifecycle events even when
the optional refresh driver is absent. Its empty-driver path can return
success. Establish which binding was expected before diagnosing a lost update.

- [ ] Compare Blog omitted, disabled for one tenant, selected with a missing
  required source and selected with a working source. A deliberate skip must
  be distinguishable from a refreshed document. Surface a missing required
  source through the owning readiness or failure path.
- [ ] Through the [delivery diagnostics](../../rustok-events-module/docs/implementation-plan.md#delivery-diagnostics),
  follow publish, withdrawal, transient failure and replay on PostgreSQL.
  Check both the stored projection and authorized search results, including
  tenant isolation. This fixture runs outside the Digital Case build.

## 2026-10-25 Blog projection cutover

`blog_projector.rs` is deleted. Blog is the fourth owner source that Search stores through
`SearchProjectionDriver`, and the last one in `rustok-search` that owned a copy of the
transactional scope replacement for a module.

- [x] The documents come from `rustok-blog`'s `BlogSearchProjectionSource`, which was
      already complete: article-body indexing through
      `crate::richtext::project_stored_article`, canonical tag and category names through
      the Blog tag service and the Taxonomy owner reader, author names through the
      `ProfileSummaryReader` port, cursor pagination over `published` + stamped posts.
- [x] The indexed corpus is the owner's public corpus. A draft is no longer stored as a
      non-public row, and unpublishing, archiving or deleting removes the document
      through `delete_entity` without asking the source to re-resolve a row it can no
      longer see. This is the same rule Pages, Docs and Forum already follow; the draft
      rows were a `blog_projector` behaviour, not a Search contract.
- [x] The author name no longer comes from `LEFT JOIN users u`: the legacy join published
      the account name of profiles whose visibility forbids it. The port answers in the
      document tenant with `ProfileSummaryAudience::Anonymous`, and a missing port
      degrades to no author name with a warning instead of a hard failure.
- [x] `UserUpdated`, `UserDeleted` and `ProfileUpdated` rebuild the tenant Blog scope
      through the driver. The author name is a related-owner value: the source cannot
      enumerate "the documents of one author" and Search cannot filter stored rows by a
      payload key it does not own, so a tenant-scoped rebuild is the only correct answer
      the neutral contract can give. It runs before the Forum inbox is given the event,
      because `UserDeleted` and `ProfileUpdated` are Forum inbox scopes and the early
      return used to keep the stale Blog author name forever.
- [x] `ForumProjectionReconciler::with_blog_source` gives the Forum sweeper the same Blog
      driver. The inbox owns tenant-wide scopes that also invalidate Blog, so a sweep that
      skipped Blog would leave a deleted account's author name in place. A host without
      the Blog module leaves the optional driver empty.
- [x] Guards were re-pointed, not weakened: `verify-search-blog-projection`,
      `verify-blog-tag-canonical-projection-source` and
      `verify-blog-category-search-reindex` now pin the owner source (tag and category
      sources, article body, public corpus) instead of the deleted SQL;
      `verify-search-projection-writer-boundary` shrank its allowlist to
      `projector_core.rs`; `verify-forum-search-rebuild-scope-preservation` pins the
      driver's `source_module`-scoped transaction and the ingestion loop instead of
      `self.blog_projector.rebuild_tenant`.
- [x] The PostgreSQL lifecycle harness runs the real owner source and a Profiles port
      stub. It also documents why the harness sets the test schema on the *startup*
      `search_path` of every pooled connection: the driver replaces a scope inside a
      transaction while the owner source answers on another connection, so one
      `SET search_path` on one checkout is not enough (and a single-connection pool would
      deadlock).

Static review only: no Rust toolchain ran in the authoring environment. The guard family
and the crate's source-text contracts are the executable part.

## 2026-10-25 Declared Search audience corpus

The audience mechanism was audited end to end and rebuilt around declared audience
classes ([ADR 2026-10-25](../../../../DECISIONS/2026-10-25-search-audience-declared-corpus.md)):

- [x] `SearchAudienceRegistry` declares each source module exactly once as
      `SearchAudienceClass::Public` or `SearchAudienceClass::Gated`; duplicate
      declarations are `conflict` errors and `with_policy` (panic + silent overwrite)
      is removed.
- [x] Undeclared modules are denied: they never pass through as public candidates and
      `public_discovery_allowed` answers `false` for them.
- [x] GraphQL `storefrontSearch` / `storefrontSearchSuggestions` and the native SSR
      adapter fail closed when the host did not compose the registry; `apps/server`
      propagates declaration and registration failures instead of `let _ =`.
- [x] The GraphQL schema now receives the registry as request data
      (`apps/server/src/graphql/schema.rs`). Search is a required module, so the manifest
      `runtime_data_factory` hook is not wired for it; without the explicit attachment the
      storefront fields resolved no registry at all and failed closed on every call.
- [x] Selected owners contribute public Search sources through the embedded
      Search ports contract. Product contributes `commerce`, Pages and Docs their
      respective slugs, Content its `CONTENT_NODE_KINDS` and legacy fallback
      `content`. Blog and Forum remain gated; an unselected owner contributes
      no public corpus even if compiled.
- [x] Content node kinds are a single closed list: `projector_core` writes
      `source_module = node.kind`, so `CONTENT_NODE_KINDS` is both the write allowlist and
      the public corpus declaration. Before this, the projector emitted `post`/`page`/
      `article`/`custom`/`block`/`menu`/`menu_item` while the host declared `content`, and
      every published CMS document would have become invisible in public Search.
- [x] `SearchAudiencePolicyPort::public_discovery_allowed` is a required method; no
      permissive default remains.
- [x] Candidate authorization is batched (`MAX_SEARCH_AUDIENCE_CANDIDATES` per call) and
      the scan is bounded by `MAX_SEARCH_AUDIENCE_SCAN_DOCUMENTS`; the former
      100-candidate *request* rejection is gone and public modules are never bounded.
- [x] One scoped SQL query (`source_module NOT IN (gated) OR document_id IN (authorized)`)
      produces totals, facets, ordering and pagination; `build_authorized_facets`, the
      `forum_visible_status` fallback and the duplicated facet vocabulary are removed.
- [x] `PortError` keeps its taxonomy across the SPI boundary: `NotFound`/`Forbidden`
      exclude a module, `Unavailable`/`Timeout` fail the request, `InvariantViolation`
      is internal.
- [x] Storefront suggestions take `StorefrontSuggestionAudience`, apply the declared
      module scope, the anonymous discovery preflight, and per-candidate authorization.
- [x] `exclude_forum`, `source_module <> 'forum'` and the exclusion special case are
      removed from `pg_engine`; the engine receives only `SearchAudienceDocumentScope`.
- [x] Query rules cannot inject a pinned document while a gated module is in scope, and
      pinned documents pass payload channel visibility for every entity type.
- [x] `npm run verify:search:audience` guards the declared corpus, the fail-closed
      boundaries, the neutral engine scope and suggestion parity.

Follow-up completed on 2026-10-25: physical removal of the legacy Forum storefront
files and of `graphql/forum_storefront.rs` (see the Phase 4 entry above).

Open follow-up:

- [ ] Decide whether Blog indexing keeps the SQL projector in this crate or switches to
      the Blog-owned `SearchProjectionSource`; today the module-side source is composed
      but not consulted by `SearchIngestionHandler`, and the two implementations must
      stay semantically identical.

## 2026-10-25 Pages and Docs projections use the neutral storage driver

`pages_projector.rs` and `docs_projector.rs` were two near-verbatim copies of
`projection_driver.rs` with the module name hard-coded and a private staging table
each. Both files are deleted. `SearchIngestionHandler` now holds one
`SearchProjectionDriver` per registered owner source (`forum`, `pages`, `docs`), so a
page or doc entity refresh, a scope rebuild, a module toggle and an entity deletion all
run through the same transactional storage path the Forum projection already used.

- The driver gained `delete_entity` (delete one entity's documents without asking the
  source, for a lifecycle event that reports the entity as gone) and one shared
  `validate_entity_type`; `refresh_entity` and `delete_entity` reject a blank or
  oversized entity type before touching the database.
- The driver now rejects a document whose `document_id` is nil. That was the invariant
  the two deleted projectors enforced locally, and the driver is the only writer, so it
  belongs to the storage contract.
- Nothing changes for a caller: `with_all_projection_sources` keeps its signature, the
  reindex target names (`pages`/`page`, `docs`/`doc`/`doc_page`) and the
  `TenantModuleToggled` handling are unchanged, and an unregistered source stays a
  no-op instead of an error. Metric operations become the driver's neutral names with a
  `source_module` label instead of `pages_projection`/`docs_projection`.
- The duplicated toggle helpers (`handle_pages_module_toggle`,
  `handle_docs_module_toggle`, `handle_forum_module_toggle`) collapsed into one
  `toggle_owner_scope`, and the same for refresh/rebuild/delete, so a fourth owner
  source does not add a fourth copy of the same dispatch.
- Still open: only `projector_core.rs` (content/product) keeps its own SQL. Blog was cut
  over in the 2026-10-25 Blog projection cutover section.

This slice was statically reviewed only: no Rust toolchain ran in the authoring
environment. The Search/Forum/LINK-FORUM-03 guard family and the crate's source-text
contracts are the executable part and were updated in the same change.

## 2026-10-16 Audience Security SPI and Projection Source Decoupling

The Search module generalizes cross-module authorization and ingestion boundaries:
1. **Audience Security SPI (`audience_security.rs`):**
   - Introduced `SearchAudiencePolicyPort` and `SearchAudienceRegistry` replacing hard-coded Forum audience couplings with a generic port-based registry.
   - Domain modules implement `SearchAudiencePolicyPort` directly (`ServerForumSearchResultEligibilityPort`), registered directly in `apps/server/src/services/mod.rs`.
   - Wired `SearchAudienceRegistry` into GraphQL `storefrontSearch` and native SSR `storefront_search_native`, providing real-time multi-module candidate post-authorization.
   - Historical Forum endpoints (`execute_forum_storefront_search` and `StorefrontSearchResultEligibilityPort`) were preserved at first as `#[deprecated]` adapter bridges over the generic SPI, satisfying ADR `2026-10-16-generic-search-audience-security-spi.md` (§3) and the then-current contract verification suites. They were physically removed on 2026-10-25 (Phase 4) once every caller, verifier and contract moved to the generic SPI.
2. **Search Projection Sources (`SearchProjectionSourceRegistry`):**
   - Generalizes projection ingestion from domain modules via `SearchProjectionSource` and `SearchProjectionSourceFactory`.
   - `SearchIngestionHandler::with_projection_sources` accepts both `blog_source` and `forum_source` registered via module runtime extensions.

## 2026-09-24 Blog projection destructive-operation guard

The Blog Search projector now validates the complete Blog/Taxonomy source-table contract before
deleting any existing Blog search documents during full or targeted upsert. It also propagates `document_key` decode failures while refreshing canonical article bodies; a malformed cursor cannot silently stop the batch scan and commit only a prefix of the rebuilt projection. A missing source table,
a missing availability row, or a database decode failure is an error, so the surrounding transaction
rolls back instead of committing an empty replacement. This keeps temporary schema availability
failures from destroying the last known-good Search projection. The Blog projection verifier and
focused fixture enforce the guard ordering and reject silent availability decode fallbacks.

## FFA/FBA status

- FFA status: `phase_b_ready`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`

## Contract and error policy completion

- [x] Expand capability matrix and contract tests
- [x] Finalize search-facing error catalog and validation policy

## Current state

`rustok-search` owns normalized search documents, PostgreSQL FTS, catalog, Blog,
and Forum projection ingestion, analytics, dictionaries, query rules,
rebuild/diagnostics, and module-owned admin/storefront surfaces. It remains
separate from `rustok-index`; consumers depend on published Search contracts
rather than index runtime types. The FFA split is `phase_b_ready` with focused
core, transport, and UI packages.

Canonical result navigation has a single owner policy:
`canonical_search_result_url` in `crates/modules/rustok-search/src/engine.rs`. It derives
product, content, Blog, and Forum URLs from normalized `SearchResultItem` values
before transport serialization. Blog navigation requires the canonical
`source_module=blog` / `entity_type=blog_post` pair and a bounded ASCII slug from
the owner-projected payload. Forum navigation requires canonical Forum
source/entity pairs and validates reply payload identity. Missing, malformed,
spoofed, traversal, whitespace, and overlong values fail closed. Content
source-module values are bounded before they enter a query string.

GraphQL Search, storefront native Search, Search admin preview, and admin global
search all delegate to this single owner policy. The storefront transport facade
returns the selected transport payload unchanged: there is no transport fallback,
no post-processing navigation module, and no local Blog or Forum route builder.
The Search admin native adapter is split into focused include-parts for API
facade, read handlers, write handlers, normalization, execution pipeline,
mapping, and support. Only the mapping part converts normalized results to admin
DTOs, and it delegates URL resolution to `canonical_search_result_url`.

The canonical URL fixture now mirrors the complete current verifier contract,
including Forum category/topic/reply routes, reply identity checks, admin Forum
permission gates, and all evidence cases. The exact leaf commands
`verify:search:canonical-url` and `test:verify:search:canonical-url` are part of
the Search FBA verify/test chains; `verify-search-fba.mjs` rejects command, order,
fixture, or evidence drift. This remains source-only evidence and does not record
runtime execution.

Blog ingestion has two executable, unrun harness layers. A routing target locks
Blog lifecycle, module-toggle, and targeted/full reindex events. An env-gated
PostgreSQL target creates an isolated schema, runs Search migrations, projects
real Blog source rows through `SearchIngestionHandler`, verifies lifecycle and
payload replacement, checks tenant-scoped full rebuild, targeted missing-post
cleanup, and module-disabled cleanup followed by enable-time rebuild. Source-table
availability resolves through the active PostgreSQL `search_path` instead of
hard-coding `public`.

The retained Blog projection evidence is
`crates/modules/rustok-search/contracts/evidence/search-blog-projection-postgres-harness.json`,
guarded by `scripts/verify/verify-search-blog-projection.mjs` and focused fixture
`scripts/verify/verify-search-blog-projection.test.mjs`. Exact commands
`verify:search:blog-projection` and `test:verify:search:blog-projection` run after
the canonical URL leaf in the Search FBA verify/test chains. The aggregate guard
locks their paths, commands, order, test targets, and `executable_no_run` status;
PostgreSQL execution remains maintainer-owned.

Forum public category, topic, and approved-reply projections support exact
category filtering through the existing bounded `category_ids` query field.
Complete Forum category-subtree filtering is not part of that field: an exact id matches
only the documents Forum projects with that identifier, and subtree expansion happens in
the Forum-owned scope port below.
Product queries now match the owner-projected `facets.category_ids`; Forum
category documents match their document identifier, while topic and reply
documents match the owner-projected `facets.category_id`.

The source-ready Forum-only storefront Search path composes two neutral optional
owner ports without importing Forum into Search. `StorefrontSearchCategoryScopePort`
expands the richer Forum category audience, while `FORUM-23B2D` adds
`StorefrontSearchResultEligibilityPort` for exact topic-local and reply
reauthorization. GraphQL `forumStorefrontSearch` and native
`search/forum-storefront-search` share one Search execution owner. It rejects a
raw result set above 100 rows, sends only typed topic/reply candidates to Forum,
preserves allowed ranking order, and computes visible totals, facets, offset, and
limit after owner eligibility. Mixed, unspecified, Product, Blog, Content, and
Forum-without-category requests remain on the existing exact-category
`storefrontSearch` path.

> Historical note: the dedicated Forum-only path described in this section was removed
> on 2026-10-25 (Phase 4). The durable design is the declared-corpus path at the top of
> this file; the owner port that survives is `SearchAudiencePolicyPort`, and category
> scope survives as the module-neutral `StorefrontSearchCategoryScopePort`.

`FORUM-23B2F1` adds an exact bounded Forum author filter without changing the
neutral `SearchQuery`, `SearchPreviewInput`, or shared storefront filter DTO.
GraphQL carries an optional Forum-specific argument and an additive native
author endpoint carries at most ten UUIDs without changing the existing native
endpoint signature. Search
matches only the existing public `payload.author.user_id` projection on Forum
topics and replies, excludes categories and missing/redacted authors while the
filter is active, then applies exact Forum owner eligibility before visible totals,
facets and pagination. The stable raw 100-candidate cap remains before author
narrowing. Query-rule pins are disabled for an active author scope so a pinned
document cannot escape the requested author set. Ordinary, mixed, Product and
admin Search paths remain unchanged. Runtime evidence remains pending.

`FORUM-23B2F2` adds exact bounded tag and solved-state filters to the same
explicit Forum-only execution owner. Tag values are trimmed, case-sensitive,
exact and intersect with AND semantics. Topics use `payload.tags`; approved
replies use Forum-projected parent `payload.topic_tags`. Solved topics require a
valid UUID or explicit null in `solution_reply_id`, while replies use the exact
current boolean `is_solution` marker; malformed projected values fail closed.
The raw 100-candidate cap remains before narrowing, all active document filters
intersect before owner eligibility, visible totals/facets/pagination are computed
after authorization, and query-rule pins remain disabled under any active document
filter. Legacy replies without `topic_tags` fail closed for tag-scoped queries until
a Forum Search reindex. Existing GraphQL/native legacy and author-only operations,
neutral DTOs, mixed/Product/admin Search and unfiltered behavior remain unchanged.
Runtime and reindex evidence remain pending.

`FORUM-23B2F3` adds a shared Forum-only locale/date execution owner while
preserving the legacy, author-only and B2F2 GraphQL/native wire operations. The requested
locale or tenant fallback is normalized once and becomes the exact PostgreSQL
FTS/typo locale, category-scope locale, owner-eligibility locale and post-scan
result assertion. Optional inclusive RFC3339 `published_from` / `published_to`
bounds use Forum-projected `payload.published_at` on topics and approved replies.
The stable raw 100-candidate cap remains before date narrowing; exact locale and
active author/tag/solved/date predicates intersect before owner eligibility and
visible totals/facets/pagination. Locale-only execution retains categories and
query-rule pins, while an active date window excludes categories and suppresses
pins. Legacy topic/reply documents without the new timestamp fail closed until a
Forum Search reindex. Neutral DTOs, `SearchQuery`, mixed/Product/admin Search and
existing wire signatures remain unchanged. Runtime and reindex evidence remain
pending.

`FORUM-23B2F4` adds an optional exact trusted-current-channel filter to the
same explicit Forum-only execution owner. Topics match their Forum-projected
`channel_slugs`; approved replies inherit `topic_channel_slugs` from the parent
topic. The filter accepts no arbitrary channel input, excludes global topics and
categories, runs before owner eligibility/totals/facets/pagination and suppresses
pins. Existing transports remain unchanged while additive current-channel
GraphQL/native operations carry the boolean. Arbitrary channel/group selection,
future topic kinds and attachment presence remain blocked on their Forum owner
contracts. Runtime and reindex evidence remain pending.

`FORUM-23B2G1` adds a durable Forum inbox ingest sequence issued by PostgreSQL.
Existing rows are deterministically backfilled, new successful inserts receive a
positive unique sequence, and claim, retry blocking, due-tenant order plus scope
watermarks use that value instead of producer timestamps and event UUIDs.
Envelope `revision_at` and `event_id` remain identity/diagnostic fields, author
redaction barriers remain unskippable, and event schemas, Forum writes, rebuilds,
public APIs and storefront query behavior remain unchanged. This is not the final
Forum-owner-issued projection revision; that owner contract and rollout
reconciliation remain pending. Runtime evidence remains pending.

Search settings have one owner boundary. Tenant-effective settings are read and
written through `SearchSettingsService` and the `search_settings` table. The
server-wide generic `platform_settings` service no longer admits a `search`
category, does not serialize bootstrap `search.api_key`, filters historical generic
Search rows from list responses, and rejects generic Search reads and writes before
database access.

`FORUM-23B2E1/B2E2` close the storefront channel authority and Product visibility
source boundary. GraphQL and native storefront Search derive channel ID and slug
from trusted `RequestContext`; caller-provided `channel_id` is now only a compatibility
assertion. Search projects Product-owned
`metadata.channel_visibility.allowed_channel_slugs`, hides missing or malformed
projections, and applies one storefront-only predicate before FTS or typo ranking.
Rows, totals, facets, attribute-filtered queries, query-rule pins and document
suggestions therefore share the trusted channel decision. Storefront query-text
suggestions are disabled because aggregate logs cannot be channel-authorized;
admin/global query suggestions remain unchanged. A Search-owned bounded
reconciler and host startup worker repair missing legacy Product projections in
PostgreSQL batches. Malformed explicit owner values remain hidden until Product is
corrected instead of entering an endless rebuild loop. Admin preview/global Search
retain the previous non-storefront path. Product channel visibility remains blocked
on that evidence: the source boundary is delivered, the maintainer-executed PostgreSQL
and transport proof is not.

The durable projection contract is also incomplete. The generic
`search_projection_inbox` and watermark schema exists, but only Forum events use
it and its background reconciler. Content, Product, Blog, locale, tenant, and
ordinary reindex work can still run directly through the process-local event
handler. Terminal handler failure or broadcast lag is logged but has no durable
Search consumer receipt, automatic retry lane, or guaranteed source rebuild, so a
projection can remain stale after recovery.

## FFA/FBA status

- FFA status: `phase_b_ready`.
- FBA status: `boundary_ready` (`core_transport_ui`).
- Provider contracts: `SearchQueryPort` and `SearchSuggestionPort` in
  `crates/modules/rustok-search/contracts/search-fba-registry.json`.
- Static provider evidence:
  `crates/modules/rustok-search/contracts/evidence/search-contract-test-static-matrix.json`.
- Executable provider fallback evidence:
  `crates/modules/rustok-search/contracts/evidence/search-runtime-fallback-smoke.json`.
- Executable provider contract evidence:
  `crates/modules/rustok-search/contracts/evidence/search-runtime-contract-smoke.json`.
- Provider invocation evidence:
  `crates/modules/rustok-search/contracts/evidence/search-runtime-invocation-trace.json`.
- Canonical URL status: `source_verified_no_compile`.
- Canonical URL evidence:
  `crates/modules/rustok-search/contracts/evidence/search-canonical-url-contract.json`.
- Canonical URL guardrail:
  `scripts/verify/verify-search-canonical-url-contract.mjs`.
- Canonical URL focused fixture:
  `scripts/verify/verify-search-canonical-url-contract.test.mjs`.
- Canonical URL leaf commands: `verify:search:canonical-url` and
  `test:verify:search:canonical-url`; both are locked into the Search FBA package
  chains by `scripts/verify/verify-search-fba.mjs`.
- Blog projection evidence:
  `crates/modules/rustok-search/contracts/evidence/search-blog-projection-postgres-harness.json`.
- Blog projection guardrail and fixture:
  `scripts/verify/verify-search-blog-projection.mjs` and
  `scripts/verify/verify-search-blog-projection.test.mjs`.
- Blog projection leaf commands: `verify:search:blog-projection` and
  `test:verify:search:blog-projection`; exact commands and aggregate order are
  locked by `scripts/verify/verify-search-fba.mjs`.
- Blog projection harness status: `executable_no_run`; execution remains user-owned
  and requires `RUSTOK_SEARCH_TEST_DATABASE_URL` or PostgreSQL `DATABASE_URL`.
- Exact Forum category filter status: `source_complete_execution_pending`.
- Exact Forum category filter contract:
  `crates/modules/rustok-forum/contracts/forum-search-exact-category-filter.json`.
- Exact Forum category filter guardrail:
  `scripts/verify/verify-search-audience-classes.mjs`.
- Forum category-subtree owner status: `source_complete_execution_pending`.
- Forum richer-audience subtree contract:
  `crates/modules/rustok-forum/contracts/forum-search-category-audience-scope.json`.
- Forum-only storefront Search composition status:
  `source_complete_execution_pending`.
- Forum-only storefront Search contract and guardrail:
  `crates/modules/rustok-forum/contracts/forum-search-storefront-scope.json` and
  `scripts/verify/verify-search-audience-classes.mjs`.
- Forum topic/reply result eligibility status:
  `source_complete_execution_pending` under `FORUM-23B2D`.
- Forum result eligibility contract and guardrail:
  `crates/modules/rustok-forum/contracts/forum-search-result-eligibility.json` and
  `scripts/verify/verify-search-audience-classes.mjs`.
- Trusted storefront channel authority status:
  `source_complete_execution_pending` under `FORUM-23B2E1`.
- Trusted channel contract and guardrail:
  `crates/modules/rustok-forum/contracts/forum-search-trusted-channel-authority.json` and
  `scripts/verify/verify-search-audience-classes.mjs`.
- Product channel visibility status:
  `source_complete_execution_pending` under `FORUM-23B2E2`.
- Product channel visibility contract and guardrail:
  `crates/modules/rustok-forum/contracts/forum-search-product-channel-visibility.json` and
  `scripts/verify/verify-search-audience-classes.mjs`.
- Exact Forum author filter status:
  `source_complete_execution_pending` under `FORUM-23B2F1`.
- Exact Forum author filter contract and guardrail:
  `crates/modules/rustok-forum/contracts/forum-search-author-filter.json` and
  `scripts/verify/verify-search-audience-classes.mjs`.
- Exact Forum tag and solved filter status:
  `source_complete_execution_pending` under `FORUM-23B2F2`.
- Exact Forum tag and solved contract and guardrail:
  `crates/modules/rustok-forum/contracts/forum-search-tag-solved-filter.json` and
  `scripts/verify/verify-search-audience-classes.mjs`.
- Exact Forum locale and date filter status:
  `source_complete_execution_pending` under `FORUM-23B2F3`.
- Exact Forum locale/date contract and guardrail:
  `crates/modules/rustok-forum/contracts/forum-search-locale-date-filter.json` and
  `scripts/verify/verify-search-audience-classes.mjs`.
- Trusted current-channel Forum filter status:
  `source_complete_execution_pending` under `FORUM-23B2F4`.
- Trusted current-channel contract and guardrail:
  `crates/modules/rustok-forum/contracts/forum-search-current-channel-filter.json` and
  `scripts/verify/verify-search-audience-classes.mjs`.
- Durable Forum inbox ingest-sequence status:
  `source_complete_execution_pending` under `FORUM-23B2G1`.
- Durable ingest-sequence contract and guardrail:
  `crates/modules/rustok-forum/contracts/forum-search-durable-ingest-sequence.json` and
  `scripts/verify/verify-forum-search-durable-ingest-sequence.mjs`.
- GraphQL and all native/admin mappings use the same Search-owned URL function.
- The removed storefront `transport/navigation.rs` path is forbidden by the
  canonical URL guardrail.
- Transport-local `derive_search_result_url`, `derive_admin_search_result_url`,
  `enrich_search_result_urls`, and Blog route constants are forbidden.
- Generic `platform_settings/search` is forbidden by the Search FBA guard.
- Blog projection table discovery and reads use the active `search_path`.
- `TenantModuleToggled(blog, false)` deletes only the current tenant Blog search
  scope; enabling the module rebuilds it from retained owner rows.
- Targeted Blog reindex deletes stale documents before source lookup, so a missing
  owner post cannot leave obsolete search data behind.
- Trusted storefront channel authority is `source_complete_execution_pending`
  under `FORUM-23B2E1`.
- Product channel visibility is `source_complete_execution_pending` under
  `FORUM-23B2E2`.
- Exact Forum author filtering is `source_complete_execution_pending` under
  `FORUM-23B2F1`.
- Exact Forum tag and solved filtering is `source_complete_execution_pending` under
  `FORUM-23B2F2`.
- Exact Forum locale and date filtering is `source_complete_execution_pending` under
  `FORUM-23B2F3`.
- Trusted current-channel Forum filtering is `source_complete_execution_pending`
  under `FORUM-23B2F4`.
- Durable Forum inbox ingest ordering is `source_complete_execution_pending` under
  `FORUM-23B2G1`; Forum-owner-issued revisions remain pending.
- Durable non-Forum projection replay/recovery remains `blocked`.

## Deployment and connector boundary

The current Search profile is embedded. The whole-module extraction pilot is
[Proposed](../../../../DECISIONS/2026-07-16-media-search-extraction-boundaries.md).
The proposed deployment contains the complete `rustok-search` owner, including
`SearchEngine`, ranking, dictionaries, query rules, analytics, URL policy, and
PostgreSQL baseline. Storefront and admin consumers would continue to use
normalized Search contracts and canonical owner routes. A provider host, isolated
storage, event replay and mounted remote consumer execution remain open.

Potential connectors such as Meilisearch, Typesense or Algolia belong inside
the Search service. A selected connector receives canonical `SearchQuery` and
document inputs and returns normalized `SearchResult` and suggestion DTOs.
Connector results pass through Search-owned mapping before transport serialization.

Complete the [catalog migration](#catalog-search-without-retired-index-tables)
before isolating the database. Search continues to own ingestion and rebuilds.

## Completed implementation slices

1. Added Blog lifecycle Search projection, targeted/full reindex, module-toggle
   handling, stale cleanup, and tenant isolation.
2. Added isolated-schema PostgreSQL Blog projection harnesses and active
   `search_path` discovery.
3. Added `canonical_search_result_url` with product, content, Blog, and Forum
   routing, bounded payload validation, source/entity ownership, and
   query-injection guards.
4. Exported the owner policy and migrated GraphQL result projection.
5. Migrated storefront native result projection to the owner policy.
6. Removed storefront post-transport navigation enrichment and deleted its source
   and focused verifier fixtures.
7. Migrated Search admin preview mapping to the owner policy.
8. Migrated admin global search to the owner policy and admitted canonical
   `blog_post` results through the Blog read permission.
9. Split the Search admin native adapter into focused source parts while preserving
   its public transport API.
10. Added current-only machine-readable evidence and negative fixtures that reject
    every transport-local URL implementation and require no transport fallback.
11. Added canonical URL ownership to the standard Search FBA gate alongside the
    provider port, fallback, runtime contract, and invocation evidence.
12. Removed the generic `platform_settings/search` execution path and added a
    fail-closed FBA ownership guard so runtime connector secrets stay inside the
    Search owner boundary.
13. Reused bounded `category_ids` for exact Forum category, topic, and approved-reply
    filtering while preserving product category relations, parameterized SQL, and
    the shared FTS/typo filter path.
14. Reconciled the canonical URL fixture with the expanded Forum/admin verifier,
    added exact verify/test leaf commands, and locked both commands plus their
    order into the Search FBA aggregate package chains.
15. Registered the existing Blog projection harness as a first-class Search FBA
    leaf, added exact verify/test commands, and bound evidence, verifier, fixture,
    test targets, status, and aggregate order without recording PostgreSQL execution.
16. Added the neutral Forum category-scope port, host adapter, explicit GraphQL and
    native Forum-only storefront Search paths, and one Search execution owner while
    preserving the existing mixed/product storefront Search behavior.
17. Added the neutral Forum result-eligibility port, Forum exact topic/reply owner,
    host adapter, bounded 100-row candidate scan, and post-authorization totals,
    facets, offset, and limit under `FORUM-23B2D`.
18. Added the Search-owned trusted storefront channel authority and bound ordinary
    plus Forum-only GraphQL/native Search to middleware `RequestContext`; the
    legacy public `channel_id` is assertion-only under `FORUM-23B2E1`.
19. Projected canonical Product channel allowlists, added bounded startup repair
    for missing legacy projections, and applied one storefront predicate to FTS,
    typo fallback, rows, totals, facets, query-rule pins and document suggestions
    under `FORUM-23B2E2`.
20. Added the exact bounded Forum author filter on public projected author identity,
    optional GraphQL plus additive native transport parity, pre-eligibility narrowing,
    post-filter totals/facets/pagination, and active-scope pin suppression under
    `FORUM-23B2F1`.
21. Added exact bounded Forum tag and solved-state filters, parent-topic tag
    projection for approved replies, additive GraphQL/native filter operations,
    pre-eligibility intersection, post-authorization totals/facets/pagination, and
    fail-closed legacy reply behavior under `FORUM-23B2F2`.
22. Added exact requested/fallback locale enforcement and inclusive RFC3339
    published date-window filtering through an additive Forum-only execution owner,
    Forum-owned topic/reply timestamp projection, post-scan locale assertion and
    fail-closed legacy projection behavior under `FORUM-23B2F3`.
23. Added trusted current-channel Forum narrowing, parent-topic channel projection
    for approved replies, additive transport parity and transactional topic-update
    invalidation under `FORUM-23B2F4`.
24. Added a PostgreSQL-issued immutable Forum inbox ingest sequence, deterministic
    existing-row backfill, sequence-based claims/due-tenant ordering and completed
    sequence watermarks under `FORUM-23B2G1`.

## Next results

1. **Complete owner-backed Forum storefront query filters.** Add arbitrary
   channel/group selection only through an exact authorized Forum owner contract;
   add topic kinds after `FORUM-22` and attachment presence after `FORUM-14`.
   **Done when:** no caller-selected audience identifier or owner policy is copied
   into Search and every result still passes exact post-retrieval eligibility.
2. **Add owner-issued Forum projection revisions.** Carry owner-issued monotonic aggregate
   revisions in versioned invalidation events and reconcile them with the delivered
   Search ingest sequence during rolling deployment. **Done when:** source revision
   watermarks reject stale owner state independently of delivery order.
3. **Generalize durable Search projection recovery.** Use the existing generic
   inbox/watermark schema for Content, Product, Blog, locale, tenant, and reindex
   events; add bounded retry, dead-letter diagnostics, ordered replay, restart and
   lag recovery, and source-of-truth rebuild evidence.
   **Done when:** terminal handler failure, transport lag, duplicate/out-of-order
   delivery, and process restart cannot leave a stale projection without an
   observable durable recovery action.
4. **Execute Forum Search eligibility evidence.** Run the neutral port tests,
   Forum owner scenarios, GraphQL/native composition, PostgreSQL candidate/result
   proof, denied topic/reply cases, broad-query failure, and `LINK-FORUM-03` after
   projection ordering is stable.
5. **Execute canonical URL evidence.** Run core URL-policy tests, GraphQL
   storefront Search, native storefront Search, Search admin preview, and admin
   global search against projected product, content, Blog, and Forum documents.
   Retain proof that malformed owner payloads remain non-navigable everywhere.
6. **Verify click analytics.** Confirm every Search surface records the canonical
   href without reconstructing routes in analytics code.
7. **Execute live Blog projection evidence.** Run routing and PostgreSQL harnesses
   and retain migration/`pg_trgm`, event-delivery, targeted missing-post cleanup,
   module-disable cleanup, and category reindex results.
8. **Execute live provider evidence.** Run query and suggestion providers under
   deadline, error, locale, tenant, channel, ranking, and catalog-filter conditions.
9. **Qualify a connector only for a measured search need.** Compare the embedded
   PostgreSQL baseline against a named consumer's latency, corpus size or
   relevance requirement. Select one external engine only if the baseline
   misses that requirement. Prove tenant/channel/locale and audience scope,
   canonical result URLs, deletes, replay, rebuild, outage behavior and a
   measured improvement through the Search owner contract.
10. **Evaluate semantic search for a named discovery flow.** Require a set of
    real queries and relevance judgments. Compare against lexical ranking and
    coordinate embedding generation with the existing AI retrieval owner.
    Require evidence that tenant and audience enforcement applies to results,
    counts and snippets. Keep one Search-owned public query path.

## Owner table search

The generated record list in both deployment profiles uses the foundation's
`rustok_core::table_search::TableSearch` on current owner titles. PostgreSQL
uses the same full-text query syntax as the
ranked engine and supports exact literal substrings. The SQLite profile
matches literal substrings. The owner applies its authorization, tenant scope
and publication filter before the distinct record count, ordering and page.

The ranked PostgreSQL engine reads count, items and facets in one repeatable
read transaction. It rejects non-representable offsets and breaks rank ties on
the unique projection key. Typo admission uses Unicode character counts and
the SQL session's case-folding semantics for the stored text and the query.

On PostgreSQL 18.6, the scoped checks exercised literal punctuation, Cyrillic
and non-adjacent full-text terms, tie ordering across pages, stable facets,
uppercase typo fallback and out-of-range offsets. The projection regression
verified that direct Content and Commerce deletes preserve generated `node`
and `product` rows and that core diagnostics and channel repair exclude those
external rows from their own scopes.

## Further verification

Run the relevant subset for the remaining integration boundaries:

- `cargo test -p rustok-server settings_service`
- `cargo test -p rustok-search engine::tests::canonical_url`
- `cargo test -p rustok-search category_filter -- --nocapture`
- `cargo test -p rustok-search storefront_category_scope -- --nocapture`
- `cargo test -p rustok-search audience_security -- --nocapture`
- `cargo test -p rustok-search storefront_product_channel_visibility -- --nocapture`
- `cargo test -p rustok-search product_channel_visibility_legacy_projection_is_detected -- --nocapture`
- `cargo test -p rustok-search product_channel_reconciliation -- --nocapture`
- `cargo test -p rustok-server --features mod-forum forum_search_category_scope -- --nocapture`
- `cargo test -p rustok-server --features mod-forum forum_search_result_eligibility -- --nocapture`
- `node scripts/verify/verify-search-audience-classes.mjs`
- `node scripts/verify/verify-search-audience-classes.mjs`
- `node scripts/verify/verify-search-audience-classes.mjs`
- `node scripts/verify/verify-search-audience-classes.mjs`
- `node scripts/verify/verify-search-audience-classes.mjs`
- `node scripts/verify/verify-search-audience-classes.mjs`
- `node scripts/verify/verify-search-audience-classes.mjs`
- `npm run verify:search:canonical-url`
- `npm run test:verify:search:canonical-url`
- `npm run verify:search:blog-projection`
- `npm run test:verify:search:blog-projection`
- `cargo test -p rustok-search --test blog_ingestion_contract_test`
- `RUSTOK_SEARCH_TEST_DATABASE_URL=postgresql://... cargo test -p rustok-search --test blog_projection_postgres_test`
- `npm run verify:search:fba`
- `npm run test:verify:search:fba`
- `npm run verify:search:ui-boundary`
- `cargo xtask module validate search`

## References

- [Crate README](../README.md)
- [Search documentation](./README.md)
- [Search FBA registry](../contracts/search-fba-registry.json)
- [Forum exact-category contract](../../rustok-forum/contracts/forum-search-exact-category-filter.json)
- [Forum category-audience scope contract](../../rustok-forum/contracts/forum-search-category-audience-scope.json)
- [Forum durable ingest-sequence contract](../../rustok-forum/contracts/forum-search-durable-ingest-sequence.json)
- [Forum trusted channel authority contract](../../rustok-forum/contracts/forum-search-trusted-channel-authority.json)
- [Forum product channel visibility contract](../../rustok-forum/contracts/forum-search-product-channel-visibility.json)


## Blog projection tenant and ownership boundary

The Blog Search projector binds every owner relation to the source post tenant, including author enrichment: `users.id = blog_posts.author_id` is insufficient by itself, so the projection also requires `users.tenant_id = blog_posts.tenant_id`. This keeps the read model aligned with the platform tenant invariant even when malformed cross-tenant owner references exist. The PostgreSQL projection harness includes a negative cross-tenant author case, while runtime execution remains maintainer-owned.


## Search projector source-of-truth boundary

The public `SearchProjector` facade delegates to the canonical `projector_core.rs` implementation. The previous `projector_legacy.rs` filename was retired because this code is current implementation, not compatibility or legacy behavior. `ensure_bootstrap` also fails closed when the database count row cannot be decoded: a missing row is the only condition that yields zero and can trigger bootstrap rebuild; database/schema decoding errors propagate instead of being converted into an empty index signal.


## 2026-09-24 Search bootstrap failure boundary

Both layers of the SearchProjector bootstrap path now propagate database count-row decoding errors. A missing count row yields no row and therefore zero; a present row that cannot be decoded is an infrastructure/schema error and must not be converted into an empty-index signal or trigger a destructive rebuild. The Search FBA verifier enforces this in the canonical projector core and facade.


## 2026-09-24 Search GraphQL error-boundary hardening

A fresh cross-surface error audit found that Search GraphQL adapters exposed `rustok_core::Error::to_string()` directly for database, external-service, serialization, cache, scripting, and internal failures. That leaked persistence/driver details through the GraphQL boundary and violated the module's own operational-error policy.

The Search GraphQL surface now has one owner-local error adapter in `graphql/mod.rs`. Caller-safe validation, not-found, authentication, and permission failures retain typed GraphQL codes; infrastructure and internal failures are mapped to the generic `INTERNAL_ERROR` message while detailed errors remain in server-side telemetry/logging. Query, mutation, and Forum Search reconciliation paths use the same adapter, eliminating transport-specific error drift. Regression tests cover redaction and typed public codes.

Runtime, build, gatekeeper, and automated tests remain maintainer-owned and unrun by the agent.

## Inventory reservation refetch (2026-11-01; source only)

- [x] Explicitly consume `inventory.reservation.changed` through existing registered module
      listeners and refetch Product/stock state; no quantity delta or Product revision spoofing.
- [x] Serialize product upsert/rebuild/delete using one tenant product-scope PostgreSQL advisory
      transaction lock before fresh reads under READ COMMITTED; use bigint stock subtraction.
- [x] Add two focused family/refusal definitions, **uncompiled/unrun**.
- [ ] Compile and prove PostgreSQL duplicate/reordered/concurrent refresh/rebuild/delete behavior.
- [ ] Prove real Outbox/Iggy/local-failure/restart/lag convergence and operational recovery.
- [ ] Keep generic Index's Inventory-owned source/revision/consumer gate separate; current
      direct-table refetch and positive-stock predicate are not owner-read/sellability contracts.

[API](../CRATE_API.md#inventory-reservation-refetch-2026-11-01-source-only) and
[source packet](../../rustok-inventory/contracts/evidence/reservation-events-source.json).
Product step 8 is still incomplete; no runtime readiness status is promoted.

### Named Product channel lifecycle

The opt-in embedded listener reconciles enrolled locales from the Channel
owner on a sealed SalesChannel refresh. Revision proof, scope replacement and
withdrawal share the Product refresh fence; an old event cannot reinstate a
deleted or inactive Channel. Shop discovery does not read these copies.

The private named query supports a host-admitted cohort of up to 16 Products
or a host-authorized complete Channel/locale scope. The latter walks the
Product owner's pages in one PostgreSQL snapshot and refuses more than 512
candidates or 4,096 admitted SKUs rather than returning partial counts. It
verifies the current localized owner documents against the enrolled copies in
batches of up to 100 Products, then reads the ranked page, totals and facets
across the admitted union once. Contextual quotes are batched separately
under the same transaction timestamp and remain subject to owner limits. For
ranked reads, Product reuses a Channel owner's decision within the batch's
transaction and exact tenant/Channel/locale instead of issuing another
availability read for every Product. Product still verifies each copy
against current publication, exact translation, price and stock facts. Product
loads published roots, exact translations, axis definitions and SKU tuples
in bounded groups, keeping the per-Product axis/SKU limits and comparing the
same full assembled documents. The Inventory owner reads up to 256 admitted
SKUs per call and Product assigns each signed quantity only to that SKU.
Missing evidence remains missing; unexpected SKU identities fail the request.
Pricing selects scoped or neutral base rows in batches of up to 256 exact
SKU/parent pairs. Product groups direct category reads without sharing category
limits between Products and reuses a Taxonomy hierarchy only for the same set
of category IDs in that transaction. Root attribute facts are fetched in bounded
Product groups; localized values stay keyed to owner value IDs. The canonical
effective form is resolved once per distinct primary category within a bounded
Product batch, never reused across snapshots. Each Product retains its own
value rows. Pricing, Inventory and Taxonomy still read
within the same snapshot.
Commerce eligibility is passed as Product-to-SKU IDs from a live owner read, so
axes cannot be satisfied by a different SKU. The internal query explicitly
selects catalog base prices or a live contextual Pricing quote (quantity,
an optional authorized price list and a host-admitted Region), and uses
proven positive stock if requested. Pricing verifies Region and currency
in the ranked transaction and applies its ordinary regional/global price
precedence.
It stores no contextual prices, neither changes neutral ranking nor exposes
a route, and does not return a checkout quote.

[The dense catalog probe](../../rustok-product/docs/implementation-plan.md#dense-catalog-and-quantity-aware-price-probe)
compares base and effective quantity-three filtering with the same exact
eligible corpus. Local median for the effective filter: 1,903 ms for one
request or 3,152 ms at four concurrent requests. This is internal evidence;
nothing in the public routing or storefront admission changed.

The dense and sparse probes also collect numeric DEBUG events from
`rustok_search::named_product_profile`. The events separate candidate
enumeration, live owner work, stored-copy verification, and PostgreSQL
ranking. Owner work is subdivided into current Product document projection
and the optional effective-price quote. Ranking is subdivided into count
and page, entity and root-attribute facets, and SKU-axis facets. These are
nested wall-clock measurements, not additive percentiles or PostgreSQL CPU
time. The probe attaches its collector to each request future and checks
the expected event counts even with four concurrent requests. Ordinary
public Search does not emit these events. No query text, identifiers or
document/price payloads are included.

Named-copy freshness remains a full equality check of the stored and current
JSON documents, inside the ranked read transaction and before count/page/facets.
It moves the already-built owner payload and facet trees into the serialized
document rather than serializing their nodes a second time. The indexed copy
still has to match every field; there is no hash, PostgreSQL numeric equality
substitution, or fallback to neutral Search. The check consumes each live
document as it verifies it, keeping only the eligibility proof for ranking.

The PostgreSQL regression changes only the stored copy: nested SKU stock,
a facet, top-level metadata, and the representation of a numeric SKU count
(`1` to `1.0`). Each case refuses the query even with no text matches;
a targeted refresh restores the current copy. This preserves the existing
Rust comparison rather than accepting numerically equal JSONB values.

The private timing event separates copy retrieval (`copy_fetch_us`,
including PostgreSQL and transfer) from Rust-side verification
(`copy_compare_us`). The latter contains stored JSONB decoding
(`copy_decode_us`), construction of the current wire value
(`copy_current_json_us`), exact equality (`copy_equality_us`), and
deallocation of the compared trees (`copy_drop_us`), plus untimed identity
checks and row handling. The substeps sum per-copy microseconds and do not
read the clock unless DEBUG profiling is enabled. The load fixture checks
that these substeps are reported once per request and fit inside the
enclosing wall time; independently reported medians are not additive.
Nothing here measures database CPU or emits document data.

Complete named Search applies its candidate budget to the Product owner's
visible Channel/locale page, not to all tenant Products. The engine requires
exact witness coverage for these already-filtered pages; the distinct cohort
mode may still filter caller IDs through the owner. See the
[scope contract](../../rustok-product/docs/implementation-plan.md#budget-named-search-by-the-visible-channellocale-scope).

Trusted internal callers may select the 1,024-Product extended complete
scope explicitly. This shares the standard complete-scope proof and retains
the 4,096-SKU cap; default requests still cap at 512. Both enumerate only
IDs in up to 100-item seek pages and rank once after every witness and stored
copy is verified. No public transport selects the extended scope.

The [1,024-Product release-profile load evidence](../../rustok-product/docs/implementation-plan.md#release-load-evidence-for-the-extended-scope)
passed with complete counts and facets. Effective-price p50 / p95 was
1,892 / 1,983 ms serial and 3,179 / 3,298 ms at concurrency four (20
samples per condition). This is the local embedded path, not mounted
storefront evidence or a public latency target.

The Product projector no longer decodes its own serialized SKU payload for
the live commerce predicate. Search still verifies the complete canonical
copy and global counts in the existing read transaction. The
[repeat release run](../../rustok-product/docs/implementation-plan.md#avoid-repeated-dictionary-reads-and-json-conversions)
preserved exactness but did not demonstrate a full-request speedup.

The Product owner's [split read/assembly profile](../../rustok-product/docs/implementation-plan.md#split-live-reads-from-document-assembly)
isolates root attribute hydration, document JSON construction and the
existing Search freshness phase. Selected option association reads were the
largest substep inside owner projection in the 1,024-Product release probe.
This is diagnostic evidence only; the query and publication contracts did
not change.

The [option membership query comparison](../../rustok-product/docs/implementation-plan.md#bound-option-memberships-without-an-unnecessary-inner-order)
reduced the Product owner read phase on paired local release runs without
altering Search's exact copy equality, global facets or public admission.

#### Isolate stored-copy decoding from exact equality

The dense effective-price release probe on local PostgreSQL measured these
phase medians (milliseconds, rounded). The 512-Product probe used 3 / 12
samples; the 1,024-Product probe used 20 per concurrency level.

| Products | Parallel queries | Freshness total | Rust verification | Decode indexed JSONB | Build current wire value | Exact equality | Free both trees |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 512 | 1 | 278 | 202 | 110 | 3 | 22 | 66 |
| 512 | 4 | 553 | 399 | 169 | 5 | 33 | 187 |
| 1,024 | 1 | 577 | 417 | 224 | 5 | 46 | 136 |
| 1,024 | 4 | 1,118 | 827 | 347 | 10 | 69 | 404 |

The 1,024-Product embedded query had p50 / p95 of 1,765 / 1,814 ms
serial and 3,121 / 3,256 ms with four parallel queries. These instrumented
runs are diagnostic, not a paired speed comparison or a storefront result.
Both load sizes preserved exact totals (248 / 504 effective-price matches),
ordered pages and root/SKU facets. The rebuild/refresh regression also
passed with missing and modified copies, including the integer/float case.

#### Verify the stored copy without rebuilding its JSON tree

The existing bounded snapshot query reads the stored JSONB as text. The
fast check walks that text with the existing Serde parser and compares
directly with the current owner value: every scalar has the same Rust
type and value, arrays are verified in order, and object keys must be
strictly ordered, unique, present in the owner value, and complete.
The parser must consume the entire document. If the check cannot prove
equality, the same text is decoded into the canonical Rust Value and
compared in full before admitting or rejecting the copy. This is not a
query fallback and does not use PostgreSQL's looser numeric equality.
Missing rows still fail before ranking. No public route or cap changed.

With this path, `copy_decode_us` measures extraction of the text from
the returned row. `copy_equality_us` includes the streaming parse and
comparison, or a full decode and comparison when required.
`copy_full_decodes` counts those legacy decodes; `copy_drop_us` now
covers the owner tree and stored text on the fast path. The comparable
aggregates across implementations are `copy_compare_us` and
`freshness_us`, not the individual nested phases.

Four local release runs on identical dense 512-Product fixtures (old,
new, new, old; a fresh PostgreSQL database per run) measured the following
ranges of run medians for the effective-price query, in milliseconds:

| Parallel queries | Rust verification before → after | Full freshness before → after | Full request before → after |
| ---: | ---: | ---: | ---: |
| 1 | 177–179 → 80–83 | 250–272 → 159–182 | 782–795 → 673–723 |
| 4 | 349–350 → 148–152 | 463–480 → 278–282 | 1,321–1,356 → 1,098–1,156 |

The median number of full decodes was zero in both candidate runs.
All four runs returned the same 248 effective-price matches, exact
first/last pages, and unchanged root and SKU facets. The rebuild/refresh
regression independently passed the missing-copy and modified-copy cases.
These are embedded PostgreSQL measurements, not mounted storefront results.

A separate 1,024-Product acceptance run preserved 504 effective-price
matches and the same ordering and facets. It recorded p50 / p95 of
1,396 / 1,465 ms serial and 2,200 / 2,327 ms at concurrency four
(20 samples per condition). The candidate's Rust verification medians
were 161 / 302 ms. This extended run is not a paired speed comparison.

The [durable Product lifecycle regression](../../rustok-product/docs/implementation-plan.md#ranked-search-durable-product-withdrawal-and-republication)
passed through the local PostgreSQL Outbox and recreated Search listener.
During a receiver outage, ranked reads excluded withdrawn Products and
refused missing republished copies. Acknowledged delivery and replay of the
older stored withdrawal converged to the current two-locale corpus.

#### Preserve exact-search failure at the storefront boundary

The private named query now returns distinct typed failures for Product
scope overflow, SKU overflow, deadline expiry and stale/missing copies.
The embedded Distribution path preserves those failures instead of encoding
them in external-error strings. An invalid request, denial, owner error or
database failure remains separate from the four cases; an exact zero-match
query still returns a successful result with zero hits.

The planned Next and Leptos adapters must render an unavailable state, not
a no-results state, when an exact response cannot be produced. Neither
overflow, timeout nor stale-copy failure may return partial hits, counts or
facets, switch to the ordinary corpus, or retry at the larger internal cap.
A budget failure is not reduced by a smaller result page or different text:
the budget covers the full authorized Channel/locale candidate set. A
larger public catalog needs a separately proven complete serving path.
No public route, client contract or limit is changed here.

Local PostgreSQL verifies that 513 visible Products refuse the default
scope even for a no-match query and a later page; a 513-Product tenant
with only 19 visible in the requested Channel can still return an exact
result. The trusted extended scope succeeds at 1,024 and refuses at
1,025. A missing last copy returns the separate stale-projection failure.

The existing storefront results panels now render a localized unavailable
alert for rejected result requests. Next clears the previous snapshot on
submission and keeps only the newest response; neither partial GraphQL data
nor old counts/facets survive failure. Leptos renders the alert without
putting transport diagnostics in the serialized result resource. A successful
zero-match response stays distinct in both clients.

The mounted Next route passed Chromium against a local fixture: a delayed
older response could not replace the latest request, a budget-error response
carrying partial data rendered no hits, counts or facets, and a later
successful zero-match response rendered the empty state. The Leptos package
passed its 21 local tests. A separate local SSR host rendered the real
`SearchView` through its selected GraphQL transport at
`/{locale}/modules/search`. Chromium with JavaScript disabled verified the
normal result, a GraphQL budget error carrying partial data, and a successful
zero-match response in English and Russian. The error rendered a localized
alert without items, facets, or raw diagnostics in the document. The English
case exercised a normal GET form submission on that route.

This exercises the mounted Leptos UI with a fixture, not the full
`apps/storefront` native server composition or a live catalog query. Neither
browser check connects the private named query to the public GraphQL or
native route.

#### Rehearse one explicit embedded Product scope

Distribution has an internal, catalog-only entry for a single host-selected
tenant/Channel/locale scope. Missing opt-in at the composition boundary
means disabled. The request uses the existing host Channel authority and
must match the selected tenant, Channel UUID, slug and effective locale.
The operation does not accept those selectors, a trusted cohort, a larger
budget, or a selected price list from its input. Inside the exact read the
live Channel/Commerce and Product checks still apply. The pilot uses the
ordinary complete bound, a five-second deadline and the same typed errors;
it does not retry on the ordinary Search corpus.

This is not a GraphQL or native storefront binding. Before exposing a
catalog-only entry, both transports must share the storefront audience
policy, return only approved result fields, and preserve failure without
partial results. Ordinary mixed-source Search must remain separate.

The PostgreSQL catalog regression exercised this internal entry: off by
default, mismatch of tenant, Channel ID, slug or locale, incomplete Channel
context, one matching Product and its axis facet, exact zero matches, a
missing copy, and budget refusal at 513 visible Products even on a later
page for text with no matches. The projection-writer verifier and all 17
Search UI boundary fixtures also passed.

#### Use the same audience gate and response shape for both storefront transports

The shared Distribution adapter requires an explicit public Commerce
declaration in the host Search audience registry before using the pilot.
With a missing registry, undeclared source or gated Commerce it refuses the
operation entirely. This pilot cannot compute a complete gated-candidate
result, so it never tries to filter a ranked page after counting.

The result exposes Product ID, title, canonical link, total and only the
requested SKU-axis facets. The stored payload cannot supply the link; SKU
commerce facts, visibility data, snippets and internal diagnostics are not
returned. A failed exact read yields only an unavailable error, not a page
with zero or partial results. Route registration, host request limits and
native/GraphQL live parity are still pending; no existing route is changed.

The PostgreSQL catalog regression confirmed the public result shape and SKU
facet, exact zero, and the same unavailable outcome for a missing registry,
stale corpus, and more than 512 visible Products. Two focused unit tests
confirmed explicit public admission, refusal of gated Commerce, and that
even a stored module route cannot change the Product link. All 17 UI
boundary verifier cases passed.

#### GraphQL entry, disabled by default

`storefrontProductCatalogSearch` is a separate operation, not a preset or
fallback for mixed-source Search. The GraphQL schema dispatches through the
Search-owned, host-installed capability. Distribution provides an explicit
constructor binding the owner and one Channel/locale scope; normal composition
does not install it. Required host effective Search policy and a real shared
Search rate limiter are checked before dispatch. The client sends text, paging,
SKU-axis selections/facets and the in-stock predicate, not tenant, channel,
locale, price list, candidate set or budget. The operation uses the same
restricted response and refuses errors without partial fields.

The Next UI, the native Leptos operation and deployment opt-in remain
unconnected. The ordinary GraphQL and native Search operations are unchanged.

The PostgreSQL catalog fixture executed this field with the explicitly
composed Distribution provider in a GraphQL schema. It verified a real
Product hit and SKU facet, exact zero, and no result on missing provider,
disabled Search, missing/exhausted quota, invalid paging, missing copy or
513 visible Products. This is not a mounted Next/Leptos or production-host
acceptance result. All 17 UI boundary verifier cases also passed.

#### Native Leptos server function

The Leptos package now has a separate Product catalog transport facade.
SSR/hydrate uses its native server function; the headless profile uses the
GraphQL operation. Both use the same normalized input bounds and explicitly
composed Product-only provider. The native host reuses the serving Search
limiter after runtime setup and derives the identical `storefront_search`
bucket from the tenant and host-trusted IP (or authenticated user / shared
anonymous identity). It reads effective Search availability from the Modules
owner; missing policy, registry, limiter or provider refuses the request.
No transport fallback or mixed-source reroute is installed.

This is a transport change, not a widget or deployment opt-in. The existing
storefront results panel and Next integration still use ordinary Search.

The mounted Leptos server-function HTTP test verified hit/zero responses,
no response page for unavailable data, missing or exhausted quota, disabled
Search and absent provider. It used the real server-function endpoint with
fixture host providers and checked the host-trusted quota identity. The
real PostgreSQL fixture separately compared the GraphQL and native service
results: same Product link, SKU facet, zero results, error for a missing copy
and for 513 visible Products, with the same anonymous quota key. The 22
storefront SSR tests and 17 UI boundary cases passed. A complete application
host build and mounting the pilot in an actual storefront remain unverified.

#### Explicit catalog view on both web storefronts

The existing Search page can now select the Product-only view with
`scope=catalog`: Next uses `/{locale}/search`, Leptos uses the host module
route. Omit this selector to keep the mixed-source page. Catalog mode does
not fetch mixed-source suggestions or presets, and failure does not fall
back to ordinary Search. Only query, page, stock and SKU-axis filters are
carried in the catalog URL; tenant, channel and effective locale are decided
by the host. Headless callers send route locale as a normal language
preference instead of a scope argument.

The GET form retains catalog scope and requested SKU axes. Selecting a SKU
facet toggles its term, resets pagination and preserves the stock filter.
A failure does not render prior or partial items, totals or facets, and
is distinct from a successful empty page. The UI selection is not provider
enrollment: the deployment still must explicitly compose the pilot for the
trusted scope, and no public navigation defaults to this view.

Chromium passed both the existing mounted Next search regression and the
explicit catalog case, with fixture GraphQL. The latter verified facet
navigation, stock, language preference, partial-response refusal, exact
zero, and no ordinary Search calls while in catalog mode. The actual Leptos
view rendered in a separate SSR fixture with JavaScript disabled in English
and Russian; catalog GET form and facet links worked, failures and zeros
remained distinct, and ordinary Search still rendered separately. This
Leptos browser fixture used the GraphQL transport; the native server
function has a separate passing HTTP test. These are not a live deployment
check with the Product provider installed. Six Next Search tests,
23 Leptos SSR unit tests, the native HTTP test and 17 boundary cases passed.
The Next app-wide typecheck still reports existing errors in Blog, Pages,
section routing and the Fly fixture, not in the changed Search files.

#### Explicit server composition

The Full server can bind one exact tenant, Channel UUID/current slug, and
locale through `rustok.search.product_catalog_pilot`. Missing configuration
installs neither provider nor listener. See the [server configuration
example](../../../../apps/server/docs/README.md#optional-exact-product-search-pilot).
The host reuses the selected embedded Product reader; it rejects an external
or incomplete owner instead of opening local fallback tables. The pilot
requires PostgreSQL, public Commerce, Search quota and indexing, and the
durable local Outbox with SalesChannel refresh enabled.

First enrollment runs before the serving extension snapshot is published.
It keyset-pages the live visible Product set and atomically replaces this
one channel/locale, with a 512-Product guard and a 30-second deadline. A
completed exact enrollment is reused on restart; individual batch copies
are not enrollment. The installed listener refreshes only the configured
tenant, Channel and locale. Missing or stale owner evidence still refuses
the entire query. Removing the setting uninstalls serving and refresh for
this scope without deleting private copies. No configuration is enabled in
a shipped environment, and ordinary Search is unchanged.

The PostgreSQL catalog regression used the actual composed Product runtime:
first enrollment found 19 Beta/en Products, a second preparation did not
advance the scope generation, and the scoped listener refreshed Beta/en
without advancing Beta/fr. For 513 visible Products the initial preflight
refused enrollment before projecting any copies; the previous stored rows
and generation remained intact. GraphQL and the native service reused the
composed provider with the same Product hit, SKU facet, zero and refusals.
The Search writer-boundary verifier passed. The local Full host startup
with the setting enabled is covered by the PostgreSQL test below.

The Full host entrypoint now has a dedicated PostgreSQL regression target,
`product_search_pilot_host_postgres`. It mounts the production router with
the selected scope and exercises both HTTP transports and the rendered
Leptos document, including after a stored copy is removed. The fixture is
documented in the server configuration guide above; the browser phase is
opt-in. The source boundary guard now checks the current Leptos GET form,
Next home render context, Product metadata adapter and client-only import;
it passed on the checkout together with all 21 Search guard fixtures.

The server and regression target type-check with the lean
`mod-commerce,embed-storefront` feature profile. The check uncovered and
cleared pre-existing Leptos compilation errors in Product, Product
Relations and the storefront section-route adapter. The local PostgreSQL
18.7 run passed: the Full host installed the pilot, GraphQL and the native
function agreed on a hit and a true zero, and loss
of the indexed copy made both transports fail closed and the Leptos
SSR page show an unavailable state. This does not verify a deployed host
or Leptos browser hydration.

The opt-in Chromium run used the mounted Next.js page and the same Full
router and disposable PostgreSQL database, with no mocked GraphQL. The
Web Channel path returned the exact Product and a true zero, then refused
the whole query after the indexed copy was removed. Next showed an
unavailable state instead of stale or empty results. The browser-facing
GraphQL endpoint refused a cross-origin POST and preserved private,
no-store responses. Next now forwards on the already admitted storefront
binding rather than rewriting the call to its listening host. The separate
client-side Search section imports the Product catalog reader without
pulling in server-rendered Product components.

The mounted regression also covers a sparse two-axis catalog on PostgreSQL.
The real SKUs are Red/Small and Blue/Large. GraphQL, the native function,
Leptos SSR and Next in Chromium agree: Red/Small finds the Product;
Red/Large returns zero rather than combining two SKUs. Both UIs offer
Blue or Small as the valid alternatives and refuse to show results or
facets when the indexed copy is missing. Chromium clicks both real facet
links before checking the impossible combination. This is correctness
evidence, not a measurement of the production HTTP burst limit.

The exact catalog transports share input validation. A malformed axis ID
is a caller error: GraphQL reports `BAD_USER_INPUT`, and the mounted native
endpoint returns HTTP 400. An unavailable provider or a stale copy still
returns no items, totals or facets. The focused Leptos HTTP tests and the
Search GraphQL unit suite passed locally. This does not change the
single-snapshot owner reads or enable the public pilot.
