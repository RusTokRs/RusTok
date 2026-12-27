# `rustok-search` Documentation

`rustok-search` — dedicated core search module of the platform. Local documentation
of the module must describe the search runtime itself, not mix it with `rustok-index`
or host-specific UI wiring.

## Purpose

- publish the canonical search API and runtime contracts;
- keep search document materialization, ranking and query normalization inside the module;
- evolve admin/storefront search surfaces over a common backend contract.

## Scope

- `search_documents` and related search-owned dictionaries/analytics storage;
- search query parsing, ranking, filter presets, typo tolerance and merchandising rules;
- admin/storefront query surfaces and module-owned UI packages;
- embedded table text matching for owner-authorized live reads. The owner
  applies its tenant and record filters and counts before pagination.
- observability, rebuild and diagnostics for search state;
- optional connector model for external search engines.

## Integration

[`SearchQueryPort` and `SearchSuggestionPort`](../src/ports.rs) expose raw
operations to trusted host and admin consumers. Public storefronts resolve
the channel and audience and use `execute_audience_eligible_search` and
`SearchSuggestionService::storefront_suggestions`. Test withdrawal and
access to results, counts, facets and suggestions through those entry points.
Native projection registration does not grant an [isolated package](../../../../docs/modules/module-authoring.md#select-an-extension-profile)
permission to publish a source or call a raw port.

- remains a separate module from `rustok-index`: `search` is responsible for UX, ranking and engine semantics, not for the shared indexed read-model substrate;
- uses PostgreSQL as the baseline engine and may be extended by separate connector crates;
- publishes module-owned migrations `search_settings`, `search_documents`, query analytics, dictionaries and typo-tolerance indexes; the server migrator must include them as part of backend schema wiring, otherwise admin/storefront search bootstrap is not considered operational;
- must keep Leptos and Next UI surfaces on the same backend contract;
- GraphQL query/mutation/types live in `rustok-search`; `apps/server` only composes roots and passes host runtime context, including the rate-limit adapter;
- event-driven ingestion is published by the module via `SearchModule::register_event_listeners(...)` and connected by the server through `ModuleRegistry`, without a separate host-owned search dispatcher;
- events are invalidation/wake-up signals, not indexed document payloads: Search re-reads the authoritative owner source before replacing its derived rows;
- domain modules deliver changes through the ingestion path without knowing about the active engine.

The [query and event delivery boundary](../README.md#query-and-event-delivery-boundary)
applies to every provider and transport: Search execution uses direct query
ports; Events is used for asynchronous refresh, not request/response. Broker
unavailability is not itself a query admission check. Required live audience
checks and freshness policy still apply.

## Deployment scope

The embedded PostgreSQL provider is the current Search profile. The isolated
whole-module service is a [proposed target](./implementation-plan.md#deployment-and-connector-boundary).
The [catalog migration](./implementation-plan.md#catalog-search-without-retired-index-tables)
tracks verification and deployment of the owner-document query path. Product
category and attribute queries no longer depend on the retired Index projections.

## Projection correctness

- The public `SearchProjector` facade is backed by the canonical `projector_core.rs` implementation; repository filenames must not preserve retired `legacy` naming for current code.
- Search projector operations are tenant-scoped: ingestion always takes `tenant_id` from `EventEnvelope`, and `PgSearchEngine` requires `SearchQuery.tenant_id`.
- The [Forum revision port](../src/forum_owner_contracts.rs) checks ordered
  heads and contiguous revision pages. The host translates its UUIDs to
  Forum storage bindings. The [checkpoint reconciler](../src/forum_owner_checkpoint.rs)
  checks delivery in batches and advances only after any required rebuild commits.
- Registered native publication sources require a current Channel binding as
  well as tenant discovery and current publication. Mounted generated records
  project a locale-qualified module route. Search validates the route against
  the owner slug and record UUID before exposing it as a result link.
- Re-delivery of events must not corrupt the read model: the projector performs a scoped delete + rebuild/upsert in a transaction, and materialized rows are written via stable `document_key`.
- A Pages unpublish event refreshes the page by ID from the owner. A page that
  remains unpublished yields no documents. A page that has since been published
  again yields its current documents. Pages reads and Search replacements run
  in the same tenant/source-locked transaction.
- Blog draft creation is not an index transition and is not consumed by Search. A create-and-publish command emits `BlogPostPublished` atomically, which is the single refresh signal; unpublish/archive/delete events remove the public document.
- The direct Content projector owns only legacy `node:<uuid>:<locale>` keys.
  Product documents are built by `ProductSearchProjectionSource` and written
  through `SearchProjectionDriver` under the `commerce` source. Product opts into
  replacing only its own legacy `product:<uuid>:<locale>` keys; the legacy Product
  predicate remains for cleanup and diagnostics. Product channel repair resolves
  the registered owner source and rebuilds through the driver. No Search-owned
  Commerce SQL writer remains.
- Blog tag projection resolves only canonical Taxonomy attachments from `blog_post_tags`, accepting `global` and `module:blog` term scopes; legacy `blog_posts.metadata.tags` is never a search source.
- A global Tag change requests refresh of each attached Blog post or Forum topic by ID
  through `index.reindex_requested`. Forum tag refreshes use the existing ordered
  projection inbox. The Forum source enumerates the topic's replies so Search refreshes
  their inherited tag payloads as well. A failed delivery can retry the same refresh
  against current owner state. Explicit tenant and source rebuilds remain supported.
- Search ingestion registers on PostgreSQL. SQLite Outbox deployments do not admit
  events to the PostgreSQL-only projector.
- Embedded owners registered through `SearchProjectionSourceFactory` can opt in to `index.reindex_requested` with the target `source:<module-slug>`. An entity request replaces all its locale documents in the tenant/source scope. A source request rebuilds that scope. Embedded PostgreSQL reads use the locked transaction for the same scope as index replacement. Storefront visibility still follows the host's declared Search audience.
- Sources whose availability can change by tenant or channel need host admission backed by the corresponding live policy. A delayed projection event cannot grant storefront visibility.
- Category membership, Product attribute filters, automatic facets and sorting
  read the owner-produced JSON in `search_documents.facets`. Missing owner
  values do not qualify for those predicates. The database does not require the
  retired Index category or attribute tables.
- The existing `attributeFilters` and `sortAttributeCode` contract is Product-level.
  SKU axis terms stay correlated with their Variant in the projection, but
  do not contribute to these filters, facets or sorting. Ranked same-SKU
  selection uses a separate embedded PostgreSQL entry point. It accepts
  bounded attribute/option UUID pairs for an admitted neutral public Product
  corpus, and calls Product dictionary/category admission in the same read
  snapshot as results, count and existing Product facets. The same Variant
  must satisfy every selected axis. This is not enabled in serving transports
  and does not evaluate SKU-price/stock predicates. Explicitly requested axis
  facets use `axis:<attribute-uuid>` groups and option UUID buckets. A group
  omits only its own axis selections, keeps every Product-level predicate and
  counts each matching Product once before pagination. Product admits current
  category rules and live option IDs in the same read transaction. Axis facets
  do not replace the separate Product-level `attr:<code>` groups.
  Before executing the ranked query, Product supplies current publication and
  neutral visibility for the bounded host-authorized cohort. For every eligible
  Product, Search compares the exact-locale document, complete SKU revision set
  and currently eligible requested axis assignments. Missing or stale copies
  fail the request; live visibility withdrawals are excluded before ranking
  and both types of facets. This does not certify coverage beyond the provided
  IDs or allow channel-specific facts to serve through the neutral query.
- GraphQL exposes `channelId`, `categoryIds`, `attributeFilters`,
  `sortAttributeCode` and `sortDesc`. Without a channel, eligible global Product
  values are used. A channel-specific Product value shadows the global
  value for the same attribute. An attribute channel does not replace
  storefront audience authorization.
- `search_documents.document_key` is the primary key. Product replaces the
  selected owner scope atomically through the Search projection driver.
- Leptos admin/storefront DTO support the same catalog filters/sort fields: admin native `#[server]` is the monolith/hydrate selected path, GraphQL remains the headless/CSR selected path. Localized facet labels come from the projection for the effective locale set by the host, without package-local query/header/cookie fallback.
- Leptos and Next admin/storefront surfaces show catalog filter/sort controls over the same contract. The Leptos storefront stores selection state in the URL via typed `snake_case` query keys (`channel_id`, `category_ids`, `attribute_code`, `attribute_values`, `sort_attribute_code`, `sort_desc`), while Next packages receive locale only from host/runtime props.
- Search UI surfaces support picker-ready host metadata: the host can pass category/attribute option lists, and Leptos/Next packages show datalist hints without a direct import from `rustok-product`. The real source of these options must remain product-owned public/admin transport.
- Standalone Leptos Playground supports native GET previews with the full typed Search filter selection, including filter-only submissions. Interactive Leptos restores and writes the same route fields; Search owns request construction and server-side validation. The Next admin host already passes real category/attribute options to the search playground via product-owned GraphQL helpers from `packages/rustok-product`; labels are requested with the host effective locale, and on error the metadata search surface remains available without hints.
- The catalog migration must preserve effective filterability, exclusion of
  detached values, stable bucket keys and localized labels. Verify supported
  virtual categories through Product before claiming coverage.
- Exact-query pinned rules do not load additional raw `search_documents` items with catalog filters; a pinned result can only rise if it is already in the filtered result set.
- `SearchProjector::ensure_bootstrap` rebuilds only the direct Content scope.
Product owner scopes are rebuilt through `SearchProjectionDriver` by tenant
reindex/module-enable events and by the bounded legacy/incomplete-document repair worker.
- Migration `m20260324_000002_create_search_documents` creates `search_vector`, the `tsvector` update trigger, GIN index `idx_search_documents_fts` and tenant-aware btree indexes `idx_search_documents_lookup` / `idx_search_documents_entity`.
- Migration `m20260325_000006_add_search_typo_tolerance_indexes` includes `pg_trgm` and creates GIN trigram indexes for `title`, `slug`, `handle` and `keywords_text`.
- GiST index is not used for the current PostgreSQL baseline: FTS and typo-tolerant paths are designed for GIN indexes. If a GiST-specific search strategy appears, it must be a separate migration with query-plan evidence.
- Live PostgreSQL gate `tests/postgres_query_plan.rs` creates 100 000 temporary documents, runs `EXPLAIN (ANALYZE, BUFFERS)` and checks GIN FTS/trigram indexes. Baseline from 2026-06-27: FTS `6.627 ms`, typo fallback `327.516 ms`.
- Typo fallback builds candidates via `UNION` of four indexed branches (`title`, `slug`, `handle`, `keywords_text`) so that the overall `OR` does not degrade into a parallel sequential scan.
- Product-owned Leptos admin transport publishes neutral `fetch_catalog_search_options`: the current-tenant native `#[server]` endpoint is the monolith/hydrate selected path, GraphQL remains the headless/CSR selected path. `apps/admin::SearchAdminComposition` already passes host effective locale/auth/tenant, checks that `product` is enabled, and maps options to a public search DTO without importing product internals inside the search UI.
- Product-owned Leptos storefront transport separately publishes public-safe category/attribute options via native `#[server]` first and GraphQL `storefrontCatalogSearchOptions(locale: String!)`. `apps/storefront::SearchStorefrontComposition` passes the host locale, checks that `product` is enabled, and maps owner DTOs to `SearchCatalogFilterOption`; the search storefront package does not import product internals.
- The Next storefront repeats the same boundary via `apps/next-frontend/src/features/search`: the host passes route locale/tenant slug, product-owned `apps/next-frontend/packages/rustok-product` reads `storefrontCatalogSearchOptions(locale: String!)`, and the search package receives only category/attribute option props.
- Both storefront transports use the Product schema projection for filter suggestions. It supplies structural category IDs and filterable Product or Both attribute codes. The suggestions leave Search query admission and ranking unchanged.

## Audience security

- The public Search corpus is declared, not inferred: `apps/server` declares public
  module classes and registers gated `SearchAudiencePolicyPort` implementations.
  A module with no declared class is never publicly discoverable.
- Native owners with tenant-wide visibility may register a `TenantSearchPublicationSource`.
  The host binds it as gated using the static settings reader. Candidate checks
  require trusted request context and exact source/entity identity. The owner
  checks current policy and publication in a bounded batch, including authenticated
  storefront requests. Published copy may stay in the index while visibility is off.
- Storefront GraphQL and native reads require the composed `SearchAudienceRegistry`;
  there is no empty-registry fallback.
- Gated candidates are scanned in bounded pages and authorized in bounded batches; the
  authorized id set is applied inside the SQL visibility filter, so SQL owns totals,
  facets, ordering and pagination.
- Storefront suggestions use the same declared scope and the same candidate
  authorization as storefront search.
- Policy `NotFound`/`Forbidden` excludes a module without failing the request;
  `Unavailable`/`Timeout` fails the request; `InvariantViolation` is internal.
- Decision record: [ADR 2026-10-25](../../../../DECISIONS/2026-10-25-search-audience-declared-corpus.md).

## Verification

- The PostgreSQL Blog projection fixture uses the embedded Blog-to-Taxonomy adapter and applies Taxonomy's migrations. It checks category labels and exact tag keys alongside publication, removal, and rebuild behavior.
- `npm run verify:search:audience`
- `cargo xtask module validate search`
- `cargo xtask module test search`
- `cargo test -p rustok-search -- --include-ignored --nocapture` with live PostgreSQL `DATABASE_URL`
- targeted tests for query normalization, ranking profiles, rebuild flows and diagnostics surfaces

## Related documents

- [README crate](../README.md)
- [Implementation plan](./implementation-plan.md)
- [Observability runbook](./observability-runbook.md)
- [ADR: boundary `index != search`](../../../../DECISIONS/2026-03-29-index-search-boundary.md)
- [ADR: declared Search audience corpus](../../../../DECISIONS/2026-10-25-search-audience-declared-corpus.md)
