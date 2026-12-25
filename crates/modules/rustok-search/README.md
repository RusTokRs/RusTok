# rustok-search

## Purpose

`rustok-search` owns normalized search, projection ingestion, ranking, result
navigation, dictionaries, analytics, diagnostics, and provider contracts for
RusToK.

## Projection data contract

Producers construct documents and pages with [`rustok-search-ports`](ports/README.md).
The embedded host and native providers use the separate
[`rustok-search-embedded`](embedded/README.md) package to register and invoke
sources. The adapter preserves transaction-aware reads; data-only producers
do not depend on it. Projection data alone neither registers a module nor
grants public discovery. The [external source smoke test](scripts/README.md#external-native-projection-smoke-test)
checks the independent producer and the embedded integration separately.

## Responsibilities

- Provide `SearchModule` metadata for the runtime registry.
- Keep PostgreSQL as the default search engine and own connector selection.
- Own module-local `search_documents`, settings, dictionaries, query rules,
  analytics, diagnostics, and rebuild behavior.
- Execute PostgreSQL FTS with `tsvector`, `websearch_to_tsquery`, `ts_rank_cd`,
  highlights, typo-tolerant fallback, filters, sorting, and facets.
- Interpret bounded `category_ids` using owner-published facts. Forum documents
  use exact projected category identity. The Product query still references
  retired tables. See the [catalog migration and clean-database checks](docs/implementation-plan.md#catalog-search-without-retired-index-tables).
- Consume Blog lifecycle and scoped rebuild events into Search-owned documents.
- Accept an optional exact Blog `tag` filter in the canonical SearchQuery and
  GraphQL SearchPreviewInput. Blog supplies normalized canonical/localized tag
  keys in `facets.tag_keys` through the Taxonomy owner; Search applies the
  PostgreSQL JSONB membership predicate alongside text/category predicates
  **before** total, facets and offset pagination. Existing projections must
  be reindexed to add `facets.tag_keys` and `facets.category_id`.
- Own canonical application URLs for normalized `SearchResultItem` values through
  `canonical_search_result_url`.
- Serve storefront Search, admin preview, and host global-search capabilities.
  GraphQL storefront Search enforces the no-tenant-override surface policy
  before performing dictionary, settings or index reads, rejecting explicit
  `tenant_id` even when it equals the current tenant. The tenant comes only
  from the trusted host request.
  Storefront Search and suggestions read only the *declared* Search corpus: the host
  declares each source module as public or gated, gated modules answer a real-time
  discovery preflight and per-candidate authorization, and modules that were never
  declared are denied. Admin Search is unaffected.
- Blog storefront documents use **gated** search audience discovery, not unconditional
  public declaration. The server host composes a thin adapter to Blog's batch
  `filter_public_search_post_ids` owner read; the Blog owner checks the live
  published timestamp, tenant, channel allowlist, active channel and Channel
  module binding before an indexed candidate becomes visible. The Search engine
  still owns ranking and SQL storage. Each grant and SQL predicate is keyed by
  `(source_module, document_id)` to avoid cross-owner UUID collisions.
  Generic storefront autocompletion uses the same owner-qualified gate.
- Provide the generic `SearchAudiencePolicyPort` and `SearchAudienceRegistry` SPI for
  domain-owned real-time audience discovery preflights and batch candidate
  authorization across dynamic access-controlled source modules, without any
  module-specific code inside the generic storefront engine.
- Publish transport-neutral `SearchQueryPort` and `SearchSuggestionPort` provider
  boundaries.
- Share PostgreSQL full-text query syntax with the foundation's
  [live owner-table filter](../../libs/rustok-core/README.md#responsibilities).
  Owner tables keep their authorization, SQL snapshot, count and paging.

Ranked PostgreSQL search reads the total, items and facets in one read-only
repeatable-read transaction. Equal scores and timestamps are ordered by the
unique document key, including when a catalog sort is active.

## Query and event delivery boundary

Search queries, suggestions, ranking and facets use the Search-owned query
ports and selected provider directly. They never publish an event or wait
for broker delivery, an event cursor or an acknowledgement. Events carries
committed source changes and scoped refresh requests to asynchronous ingestion
only. Rebuild and repair read authoritative owner state, not transport history.
Delivery lag affects projection freshness, not query admission by itself;
live audience checks, tenant scope and required freshness still fail closed.
This is not a guarantee of host availability during startup or cutover.

The normative rule is the [owner-local operations ADR](../../../DECISIONS/2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md).

## Result navigation ownership

`canonical_search_result_url` is the only application-route policy for Search
results. It derives product, content, and Blog routes before transport
serialization.

Blog navigation requires the canonical `source_module=blog` /
`entity_type=blog_post` pair and a bounded ASCII slug from the Blog projector.
Missing, malformed, spoofed, traversal, whitespace, and overlong slugs fail
closed. Content source-module values are validated before they can enter a query
string.

GraphQL Search, storefront native Search, Search admin preview, and admin global
search all delegate to this function. The storefront transport facade returns the
selected payload unchanged. There is no post-transport navigation enrichment,
transport-local Blog route builder, or compatibility URL implementation.

For a standalone localized owner, Search consumes the same sealed refresh fact
as Index through the selected Events route. It loads title, revision and ranking
timestamps through the owner port and waits for the committed revision named in the fact. The
audience policy checks the current exact copy. PostgreSQL uses the approved
owner, kind, ID, locale, revision and title for ranking, totals and facets.
The same identity is required if the projection changes after the owner
check. ID-only suggestion candidates are excluded for this profile.

## Interactions

- Depends on `rustok-core` for module and event contracts.
- Uses `rustok-api` provider contexts and errors at the FBA boundary.
- May ingest domain tables or neutral read models but keeps its own search storage
  and runtime.
- Content document tags are projected from `nodes.metadata.tags`; Search does not
  read the removed taggable join model.
- Forum category documents carry only the ids Forum projected.
  Search does not resolve descendants or copy Forum tree policy: a category root is
  expanded by the Forum-owned storefront scope service before Search execution, and
  topic/reply eligibility is resolved by Forum owners on current state.
- Is composed by `apps/server`, `apps/admin`, and `apps/storefront` through module
  contracts rather than host-owned Search logic.
- Keeps external engine integrations behind Search-owned connector crates.
- Is a candidate for the [proposed whole-module extraction pilot](../../../DECISIONS/2026-07-16-media-search-extraction-boundaries.md). PostgreSQL and future
  Meilisearch/Typesense/Algolia engines stay behind Search-owned contracts.

## Entry points

- `projector_core.rs` is the canonical implementation behind the public `SearchProjector` facade; no retired `legacy` projector source remains.
- `SearchModule`
- `SearchEngine` / `SearchEngineKind`
- `SearchConnectorDescriptor`
- `PgSearchEngine`
- `SearchQueryPort`
- `SearchSuggestionPort`
- `SearchAudiencePolicyPort` / `SearchAudienceRegistry` / `SearchAudienceClass`
- `SearchCandidateDescriptor` / `resolve_audience_eligible_candidates`
- `execute_audience_eligible_search` / `StorefrontSearchAudienceContext`
- `SearchAudienceDocumentScope`
- `StorefrontSuggestionAudience`
- `canonical_search_result_url`
- `graphql::SearchQueryRoot` / `graphql::SearchMutationRoot`

## Capability matrix

| Capability | Primary surface | Consumer | Boundary |
|---|---|---|---|
| Public search | `storefrontSearch` | Storefronts | Tenant-scoped, published/public documents only |
| Audience security | `resolve_audience_eligible_candidates` | Storefronts | Multi-module real-time candidate post-authorization and preflight discovery |
| Suggestions | `storefrontSearchSuggestions` | Storefronts | Same public visibility boundary as search |
| Click tracking | `trackSearchClick` | Storefronts/admin | Best-effort analytics write using canonical href |
| Admin preview | `searchPreview` / `searchSettingsPreview` | Admin packages | Authenticated tenant-scoped control plane |
| Host quick search | `adminGlobalSearch` | Admin shell/KBar | Permission-filtered canonical results |
| Diagnostics | `searchDiagnostics` | Operators | Tenant-scoped lag and consistency inspection |
| Analytics | `searchAnalytics` | Operators | Query, CTR, abandonment, and latency analysis |
| Dictionaries | dictionary queries/mutations | Operators | Tenant-owned synonyms, stop words, and pin rules |
| Settings/rebuild | `triggerSearchRebuild` and settings mutations | Operators | Permission-gated and event-published |

## Error catalog and validation policy

- Invalid engines, ranking profiles, presets, filters, dictionary values, UUIDs,
  and malformed route payloads are rejected before execution.
- Admin/control-plane surfaces require authenticated tenant-scoped authority.
- Public storefront surfaces remain read-only.
- Storage and connector failures are operational failures, not caller validation
  errors. GraphQL maps them to a generic `INTERNAL_ERROR` response while retaining
  detailed diagnostics only in server-side telemetry/logging; validation, not-found,
  authentication and permission failures keep their typed public codes.
- Ranking profiles use stable identifiers: `balanced`, `exact`, `fresh`,
  `catalog`, and `content`.
- Filter/preset keys use bounded normalized ASCII identifiers.
- Query normalization trims input, removes configured stop words, and expands
  tenant-owned synonyms before FTS execution.

## FBA provider boundary

- `SearchQueryPort` and `SearchSuggestionPort` define `search.query`.
- The in-process provider is `PgSearchEngine`; provider calls use shared read
  deadline semantics, locale fallback, and `PortError` mapping.
- Provider registry:
  `contracts/search-fba-registry.json`.
- Static evidence:
  `contracts/evidence/search-contract-test-static-matrix.json`.
- Runtime fallback evidence:
  `contracts/evidence/search-runtime-fallback-smoke.json`.
- Runtime contract evidence:
  `contracts/evidence/search-runtime-contract-smoke.json`.
- Invocation evidence:
  `contracts/evidence/search-runtime-invocation-trace.json`.
- Canonical URL evidence:
  `contracts/evidence/search-canonical-url-contract.json`.
- `npm run verify:search:fba` checks provider contracts and current-only canonical
  URL ownership without compiling the workspace.

## Audience Security and Legacy Retirement Path

The historical specialized Forum search execution pipeline
(`forum_storefront_execution.rs`, `storefront_result_eligibility.rs`) is retired in
favor of the generic **Audience Security SPI** (`audience_security.rs`), governed by
[ADR 2026-10-25](../../../DECISIONS/2026-10-25-search-audience-declared-corpus.md).

### Declared audience classes

Every source module that writes `search_documents` must be declared exactly once:

- `SearchAudienceRegistry::declare_public_modules([...])` declares public discovery
  modules. Selected native owners supply these declarations through
  `rustok_search_embedded::register_public_search_sources`.
- `SearchAudienceRegistry::register(policy)` declares a gated module and registers its
  `SearchAudiencePolicyPort`.

Declaring a module twice is a `conflict` error. A module with **no** declared class is
never publicly discoverable: candidates from it are denied with an operator warning, and
`public_discovery_allowed` answers `false`. The host consumes declarations from
selected native owners: Product contributes its historical `commerce` source;
Pages and Docs contribute their own sources; Content contributes its
`CONTENT_NODE_KINDS` and the legacy `content` fallback bucket. Blog and Forum
have gated policies, and other native modules can contribute gated publication
sources through the public API. An unselected owner contributes no public
declaration, even if its code is compiled or old indexed rows remain.
Any duplicate declaration fails host composition. Projection registration alone
never implies public admission.

### Execution model

1. The request scope is resolved against the declared corpus; undeclared modules are
   denied and unused classes never reach SQL.
2. Anonymous requests run the per-module public discovery preflight; a closed or
   disabled module is excluded instead of failing the request (authenticated callers are
   authorized per candidate, because discovery gating is a public-surface concept).
3. Gated candidates are scanned in `AUDIENCE_CANDIDATE_SCAN_PAGE_SIZE` pages and
   authorized in batches of at most `MAX_SEARCH_AUDIENCE_CANDIDATES`. A scan above
   `MAX_SEARCH_AUDIENCE_SCAN_DOCUMENTS` is a documented `Validation` error; public
   modules are never bounded by it.
4. The authorized ids are applied inside the SQL visibility filter
   (`(source_module NOT IN (gated) OR document_id IN (authorized))`), so totals, facets,
   ordering and pagination are computed by PostgreSQL over the authorized row set. There
   is no second facet vocabulary and no in-memory pagination.
5. Storefront query rules may reorder the authorized page; they may inject an extra
   pinned document only when no gated module is in scope, and injected documents are
   checked for payload channel visibility for every entity type.

### SPI error contract

- `Ok(false)`, `NotFound`, `Forbidden` — module unavailable to this caller: its
  documents are excluded, the request succeeds.
- `Unavailable`, `Timeout` — operational failure: the request fails without partial
  results.
- `Validation`, `Conflict` — caller error; `InvariantViolation` — internal error.

### Boundaries and fail-closed defaults

- `apps/server` attaches the composed registry to the GraphQL schema data
  (`graphql_runtime_inputs.shared_get::<SearchAudienceRegistry>()`); schema construction
  fails when the host did not compose it. Search is a required module, so the manifest
  `runtime_data_factory` hook is not wired for it and the attachment is explicit.
- GraphQL `storefrontSearch` / `storefrontSearchSuggestions` and the native SSR adapter
  return an explicit error when the request data has no `SearchAudienceRegistry`. They
  never fall back to an empty registry.
- Storefront suggestions use the same corpus: declared module scope, public discovery
  preflight, and per-candidate authorization for gated modules.
- `SearchAudiencePolicyPort::public_discovery_allowed` has no permissive default; every
  gated policy states it.
- The generic engine receives only `SearchAudienceDocumentScope`; `exclude_forum` and
  `source_module <> 'forum'` no longer exist in `pg_engine`.

### Retired legacy surface (Phase 4, complete)

Nothing of the specialized Forum storefront pipeline remains, not even as a
`#[deprecated]` bridge:

- deleted from `rustok-search`: `forum_storefront_execution.rs`,
  `forum_storefront_execution_public.rs`, `storefront_result_eligibility.rs`,
  `forum_document_filters.rs`, `forum_current_channel_filter.rs` and
  `graphql/forum_storefront.rs`;
- deleted from `rustok-search-storefront`: `transport/forum_graphql_adapter.rs` and
  `transport/forum_native_server_adapter.rs`;
- deleted the matching `forumStorefrontSearch` operation, the
  `execute_forum_storefront_search` entry point and `StorefrontSearchResultEligibilityPort`
  in every form (type, shared alias, resolver function, candidate kind).

The generic path is the only path: one `execute_audience_eligible_search` executor over
`storefrontSearch`, one `SearchAudiencePolicyPort` implementation per gated module
(`apps/server/src/services/forum_search_result_eligibility.rs` for Forum), and one
`StorefrontSearchCategoryScopePort` capability that the owner module implements and
declares with `source_module()`. `npm run verify:search:audience` fails when any retired
file or symbol reappears.

## Current architecture

- Search queries are read-only and never bootstrap indexes on request paths.
- `SearchIngestionHandler` updates `search_documents` asynchronously from domain
  events and handles targeted/full rebuilds and module toggles.
- Rebuilds are transactional so consumers do not observe partial tenant indexes.
- Blog projection follows the active PostgreSQL `search_path` and removes stale
  documents before source lookup; author enrichment is tenant-scoped by both user
  identity and source-post tenant, so malformed cross-tenant author references do
  not populate Search metadata.
- Product filters use normalized category, channel, and attribute projections.
- Exact Forum category filtering reuses `category_ids`: category documents match
  their document identifier and topic/reply documents match the public
  `facets.category_id` value. Search does not resolve descendants or copy Forum
  tree policy.
- GraphQL and native Leptos transports expose the same normalized query/result
  fields.
- The Search admin native adapter is split into focused API, read, write,
  normalization, pipeline, mapping, and support parts. Its mapping part delegates
  result URLs to the Search owner policy.
- Admin global search admits canonical Blog result types only under
  `BLOG_POSTS_READ` and fails closed for unknown source/entity pairs.
- Storefront transport selection does not mutate returned result URLs.
- Dictionaries and exact-query pin rules are tenant-owned.
- Diagnostics expose lagging, missing, orphaned, and inconsistent documents.
- Analytics expose volume, zero-result rate, latency, CTR, abandonment, and query
  intelligence.
- External engines cannot bypass Search ports, owner URL mapping, or connector
  credentials isolation.

## Verification

- `npm run verify:search:audience`
- `npm run verify:search:fba`
- `npm run verify:search:ui-boundary`
- `node scripts/verify/verify-search-canonical-url-contract.mjs`
- `node scripts/verify/verify-search-canonical-url-contract.test.mjs`
- `node scripts/verify/verify-search-blog-projection.mjs`
- `node scripts/verify/verify-search-blog-projection.test.mjs`
- `node scripts/verify/verify-search-audience-classes.mjs`
- `cargo test -p rustok-search engine::tests::canonical_url`
- `cargo test -p rustok-search category_filter -- --nocapture`
- `cargo xtask module validate search`

## Known Limitations / Pending Implementation

The items below are implementation/evidence gaps. They are not hidden behind compatibility wrappers.
Each one has a follow-up task in
[`docs/implementation-plan.md`](./docs/implementation-plan.md).

- PostgreSQL is the current Search engine. External connector selection and
  semantic discovery are conditional items in [Next results](docs/implementation-plan.md#next-results).
- The isolated Search service is proposed. The embedded PostgreSQL baseline and
  source/evidence gates for the query ports do not establish a remote provider host.
  Query-time access to Index projections, event replay and mounted consumer paths
  remain [isolation gates](docs/implementation-plan.md#deployment-and-connector-boundary).
- Product documents now have one writer: the registered Product owner source through
  SearchProjectionDriver. Product/Variant events refetch current owner facts, Product
  deletion is a refetch (so delayed deletes cannot erase republication), and taxonomy
  category lifecycle events rebuild the Product scope. Entity deletion now shares the
  source/tenant transaction lock with refresh and rebuild. Product channel repair also
  rebuilds through the owner source. These changes are source-only and uncompiled/unrun;
  concurrent PostgreSQL convergence, channel withdrawal without a Product event and
  locale/channel admission remain unverified. PgSearchEngine now reads Product category/attribute filters, facets and sort
  keys from owner-projected `facets`. Clean-schema PostgreSQL, channel/locale
  parity and existing-document repair remain unverified.
- The Forum-only Search filters are owner-side. `storefrontSearch` accepts no Forum
  argument: author, tag, solved-state, locale, inclusive published-date and trusted
  current-channel narrowing are owned by the Forum read surface
  (`forumStorefrontAudienceTopics` / `forumTopics`) and by the host
  `SearchAudiencePolicyPort`, so Search never learns a Forum field. No storefront
  surface renders additional filter controls yet. Owner plan: `FORUM-23B2F1` to
  `FORUM-23B2F4`, now scoped to the generic surface.
- Storefront query-text suggestions remain disabled because the aggregate query logs
  cannot be channel-authorized; admin and global query suggestions are unchanged.
  Owner plan: `FORUM-23B2E1`/`FORUM-23B2E2`.
- Runtime evidence for the Forum projection slices is maintainer-owned and not retained:
  PostgreSQL ordering, restart, retry, Iggy delivery and multi-process contention proofs
  stay `source_complete_execution_pending`, and `scripts/verify/verify-forum-search-*.mjs`
  guards assert the source contracts only.

## Docs

- [CRATE_API.md](CRATE_API.md)
- [Module docs](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
- [Platform docs index](../../../docs/index.md)
