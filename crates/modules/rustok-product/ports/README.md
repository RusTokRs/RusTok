# rustok-product-ports

Canonical FBA contract crate for `rustok-product`.

Publishes:
- [Named Search snapshot](src/search_projection.rs): generic ProductNamedSearchReadPort and borrowed ProductNamedSearchAdmissionPort for candidate paging, exact Channel admission, bounded axis witnesses and document copies in the same caller transaction. Product commerce facts and Search axis/document DTOs are storage-independent. The host selects the native Channel and Product capabilities; effective pricing additionally requires the selected Product variant pricing reference. No remote transaction or serving route is implied.
- [Catalog query grammar](src/catalog_query_input.rs): portable Storefront/Admin request parsing, exact bounded search and grouped attribute filtering. The native Product owner delegates its compatibility extensions to this same validation, preserving its existing error type.
- [Channel visibility](src/channel_visibility.rs): canonical metadata normalization and fail-closed public admission, shared by Product and checkout.
- [Inventory refusal presentation](src/inventory_error.rs) and portable `ProductPublicError`: stable safe error envelopes shared by owner and consumers; no storage/runtime dependency.
- Optional `presentation` feature: [media presentation](src/media_presentation.rs) resolves selected Media public images with tenant and identity proof, deadline and bounded fan-out; category projection remains pure. Base and gRPC contracts do not require this feature.
- `ProductCatalogReadPort`: Storefront, administrative, and checkout catalog projection reads. Native host composition exposes the selected `Option<Arc<dyn ProductCatalogReadPort>>` in `HostRuntimeContext`; absence means unavailable, not permission to construct a local Product owner. Inventory Admin uses only this port package; Product Admin list/facets and mounted Commerce checkout (REST, GraphQL, native Order) use the same selected binding. Completed checkout replay may read its durable receipt without Product or Inventory; fresh planning requires both.
- `ProductStorefrontHttpReadPort`: Published catalog list used by Commerce REST, selected by an explicit optional host binding.
- [`ProductStorefrontDetailReadPort`, `ProductStorefrontCatalogListPort`](src/storefront_catalog.rs): selected buyer detail including the owner's stock hydration policy, and filtered public catalog list. The list binding checks exact tag and price scope even on empty pages; it is a pure Arc wrapper, not an ORM/runtime service. The Product owner implements detail with the existing deadline, channel, tenant/SKU and stock hydration rules. Native Product Storefront and Commerce use the same optional host capabilities. `ProductStorefrontStockHydrator` is the existing portable collaboration declaration; native Inventory/Distribution select its implementation.
- `ProductStorefrontAttributeFilterReadPort`: Storefront attribute terms for Index comparison.
- `ProductVariantIdentityReadPort`: Tenant-scoped variant identity lookup and enumeration. Marketplace Listing uses the exact response validator on draft creation.
- [`ProductVariantPublicationReadPort`](src/variant_publication.rs): optional
  exact Product/SKU editorial publication observation for one named Channel.
  Listing uses it for fresh publish/reactivate and current eligibility, not
  historic receipt replay. The embedded Product owner reads one snapshot;
  external profiles must explicitly select a publication provider. No stock,
  price, active Channel identity, translation, remote transaction or gRPC
  endpoint is implied.
- [`ProductStructuralReferencePort`](src/structural_reference.rs): Generic borrowed native transaction proof for Bundle owner/parts/SKU and Relations source/target. Nonlocking proofs preserve composite FK admission; separate source lock retains NO KEY UPDATE compatibility with reciprocal target checks. No ORM or remote transaction claim.
- `ProductVariantInventoryReferenceReadPort`: Bounded nonlocking backorder policy observation.
- `ProductVariantInventoryTransactionPort` and `ProductInventoryPort`: Native
  transaction collaboration declarations. The caller selects concrete borrowed
  transaction/connection and error types; this crate introduces no ORM dependency
  or remote transaction promise. Product owns variant/parent proof; Inventory
  owns stock lifecycle and returns typed refusals. The native reference
  interface also provides the sorted complete deletion lock, nonlocking
  parent/SKU subset proof and bounded tenant cursor. The generic
  `ProductInventoryNativePorts<T, E>` pair lets a composition root pass the
  selected read and transaction capability together without a Product runtime
  dependency in the consuming owner.
- [Native PostgreSQL Collection candidate facts](src/postgres_projection.rs):
  the bounded Commerce comparison composes Product identity/category/type and
  Commerce membership in one statement. The owner relation checks the exact
  persistent native schema; it does not authorize storefront publication or
  imply a remote transaction.
- `ProductVariantReplayPort`: Versioned live variants and deletion identities for Index.
- `ProductLocaleReplayPort`: Versioned localized Product cards and deletion identities for Index.
- `ProductCatalogCommandPort`: Mutating lifecycle and catalog commands. The native host publishes an authoritative optional command port, used by Commerce REST and GraphQL and Product Admin native SKU/axes operations.
- [`ProductCatalogSchemaReadPort` and `ProductCatalogSchemaWritePort`](src/schema.rs): canonical directory, lifecycle, category copy/SEO/move, bindings, effective form and attribute-value DTOs. Product Admin SSR and Commerce GraphQL select the authoritative optional public bindings published by the host. Definitions and receipt-key derivation are independent of SeaORM; owner validation, transactions and receipt finalization remain in Product. Missing optional operations return unavailable. Publication here does not imply a gRPC method.
- [`ProductMediaReferencePort` and `ProductMediaMaintenancePort`](src/media.rs): durable Media retention references and operator audit/backfill/release DTOs; the host adapts selected Media ports and publishes the optional maintenance binding for Commerce REST; Product retains authorization, deadlines and lifecycle workers.
- [`ProductShippingProfilePort`](src/shipping_profile.rs): selected active tenant shipping-profile admission within first execution of a Product receipt.
- [`ProductTaxonomyPort<C,T,E,S>`](src/taxonomy.rs): Product-owned
  category hierarchy and term-name reads, tag admission, exact category
  copy/move/delete proofs and writes on the caller's borrowed pool/transaction.
  Native composition supplies concrete handle, error and admitted image-scope
  types; an absent optional capability is a typed dependency failure. No
  database runtime or independent remote transaction is implied.
- [`ProductCategoryImageAdminPort`](src/category_image.rs): trusted selected
  admin read and CAS assignment/clear. Context carries authenticated tenant,
  grant and permission facts; Product checks these, effective module policy
  and Media access before calling the same selected native Taxonomy owner.
  Browser transports preserve the full-width revision as a string. No remote
  image command or new retention rollout is implied.

- `ProductAttachedValuesReadPort`: Locale-aware Product attached fields in the
  embedded and authenticated gRPC profiles.
- `ProductAttachedValuesWritePort`: Update and delete Product attached fields
  with a deadline and a stable key. Writes require owner-transaction lifecycle admission.
- Canonical DTOs, requests, and domain models. Storefront facets can share the
  list's exact Brand membership predicate. Each nonempty facet reply confirms
  the applied scope, so an older remote provider cannot return unscoped counts
  for a Brand-filtered grid. The optional price selector is inclusive and bound
  to one currency; row membership and the price displayed on each card come from
  the same owner price snapshot. Lists and facet buckets echo the price scope.
  This first owner path is bounded to 256 candidate Products and 2,048 variants
  with embedded Pricing. It refuses larger or remote-Pricing scopes instead of
  filtering a page, mixing price snapshots or falling back to an unselected owner.
  An optional capability probe checks those same limits against the shared
  drill-down population before a storefront presents Price controls.
- Optional `grpc-client` and `grpc-server` tonic adapters.

## Deployment Configuration

- `RUSTOK_PRODUCT_DEPLOYMENT=embedded` (default): Product runs within the modular monolith.
- `RUSTOK_PRODUCT_CATALOG_PROVIDER=grpc`: Product catalog reads are delegated to a remote gRPC service.
- `RUSTOK_PRODUCT_CATALOG_GRPC_ENDPOINT`: gRPC endpoint URL (e.g. `https://product.internal:50051`).
- `RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN`: Shared secret bearer token for authentication.
- `RUSTOK_PRODUCT_ATTACHED_VALUES_READ_GRPC_BEARER_TOKEN`: Optional credential
  for `ReadAttachedValues`. Configure the same value on the consuming host and
  Product service. Use a credential distinct from both catalog credentials.
- `RUSTOK_PRODUCT_ATTACHED_VALUES_WRITE_GRPC_BEARER_TOKEN`: Optional credential
  for `UpdateAttachedValues` and `DeleteAttachedValues`. Set it on the Product
  service and the host selecting gRPC commands. It must differ from the catalog
  credentials and the attached-value read credential. This grants access to the
  RPC, not permission to write: the standalone owner currently returns unavailable
  because it cannot hold the authoritative Modules fences through commit.
- `RUSTOK_PRODUCT_CATALOG_GRPC_ALLOW_INSECURE_LOOPBACK=true`: Allow plaintext HTTP only on loopback interfaces (`127.0.0.1`, `::1`).

Invalid configuration or connection failure stops startup immediately.
Connection success establishes transport reachability. The server checks the
credential, tenant context and operation grant when it handles an RPC; a
successful connection alone does not establish command-service availability.
See the [owner's service configuration](../README.md#standalone-service-configuration).

When the Product read provider is `grpc`, Flex GraphQL uses the selected remote
attached-value port if its credential is configured. Without that binding the
operation returns unavailable. The resolver checks the caller's Flex read
permission before delegating to Product, which enforces tenant scope and resolves
the requested locale with its usual fallback policy.

Flex GraphQL accepts `idempotencyKey` on `updateAttachedValues` and
`deleteAttachedValues`. The remote Product command profile requires it. Reuse
the same key and payload to retry a logical command. The host scopes the key to
the authenticated principal, tenant, operation and product. A successful retry
returns the committed result, including the original update snapshot. A key
reused with a different payload returns `CONFLICT`.
Embedded callers may omit the key. Such a call receives a fresh key, so client
retries need an explicit key for deduplication in embedded mode as well.

The catalog read credential covers both storefront list RPCs.
`ListLegacyStorefrontHttpProducts` serves `GET /store/products` with a limit of
100 rows. `ListLegacyStorefrontProducts` serves the GraphQL `storefrontProducts`
field with a limit of 48 rows. Each RPC preserves its existing owner projection.
A standalone Product instance without a Taxonomy provider returns a retryable
unavailable error if listing the requested page requires resolving tag names.
`ResolveStorefrontAttributeFilters` uses that same read credential and a typed
Protobuf request and response. Product alone resolves localized scalar terms,
active option identities and the explicit never-match predicate. A provider
that does not implement the capability is unavailable, not an empty filter.
The RPC neither returns schema administration projections nor resolves categories.

The gRPC client preserves structured owner errors. Bare `DeadlineExceeded` and
`Cancelled` statuses are retryable timeouts because Tonic can report an expired
transport deadline as `Cancelled`. A command whose response timed out may have
committed. Reuse the original idempotency key and payload to recover its result.

Variant edits and removals use `UpdateVariantWithRevision` and
`DeleteVariantWithRevision`. Send the revision from the loaded Variant with a
stable command key. The Product owner checks the revision under the write lock
and includes it in the receipt request. The new method names fence mixed
deployments. An older provider cannot accept a write without enforcing the
revision, and newer providers have no handler for either old method name.

## Authentication

- Client authentication: `ProductCatalogGrpcBearerToken` attaches `Authorization: Bearer ...` and `x-rustok-tenant-id`.
- Server authentication: Servers must use `ProductCatalogGrpcBearerInterceptor`, which compares the complete authorization value in constant time.
- Configured via `RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN`.
- The ordinary catalog read credential has its existing operation grants. The
  attached-value read credential grants only `ReadAttachedValues` on the same endpoint.
- The attached-value write credential grants only the two donor mutations.
  The Product service authenticates them as its configured command service actor.
  The Product event includes the human actor on embedded user requests. Service
  requests carry no human attribution in that event.
- Note: TLS and authentication solve separate problems; TLS protects data in transit while bearer tokens authenticate callers.


## ProductVariant replay

`ProductVariantReplayPort` loads exact variant IDs and scans by increasing
variant ID. The owner returns a source revision with each live projection or
retained deletion identity. An omitted exact-load row represents absence of
owner evidence. Consumers carry the tenant in `PortContext` and submit a
bounded deadline. Scan pages accept up to 1,000 entries and exact loads accept
up to 256 IDs.

The optional gRPC methods `ScanVariantReplay` and `LoadVariantReplay` require a
dedicated service credential. The Product service assigns the authenticated
actor and replay grant. The embedded adapter applies the same owner policy.

## Localized Product replay

`ScanLocaleReplay` and `LoadLocaleReplay` use a dedicated locale replay token.
Each entry carries the graph projection epoch as `source_version` and the exact live or
retained locale revision as `product_source_version`. Index uses the locale revision to
fence refresh events and persists mutations at the graph epoch. Deploy the Product host that
supplies both fields before upgrading a remote consumer to this contract.
Product checks the exact locale, graph epoch and Channel witness. Cursor order
and mutation identity are shared between embedded and remote deployment.
The standalone service uses its Channel identity provider to confirm the live
witness before handing rows to Index.

`ScanLocaleReplay` uses unary responses bounded by the default 4 MiB gRPC receive limit.
The adapter can return a shorter prefix than the requested entry limit, with `next` naming
the last returned Product/locale key. Continue until `next` is absent. The Index source
accepts these shorter pages. Entries keep their full contents and owner revisions.
An individual entry that cannot fit returns the nonretryable
`product.locale_replay_entry_too_large` error.

The transport tests cover JSON escaping, continuation preservation, terminal empty pages and
oversized individual entries. `LoadLocaleReplay` remains an exact-key operation with its
existing unary message-size constraint.

On 2026-11-22 the separate-process PostgreSQL fixture in
[`channel_convergence_service_postgres.rs`](../tests/channel_convergence_service_postgres.rs)
passed with eleven localized entries carrying 512 KiB descriptions, verifying pagination
across the gRPC size boundary and two locales of the same Product without missing or duplicate keys.


Pricing native collaboration is declared in `pricing_lifecycle`: the generic
`ProductPricingPort` accepts caller-owned database/transaction and error types;
`ProductVariantPricingReferencePort` supplies exact tenant/SKU/parent proofs
with a Product-owned lock. The selected `ProductCatalogPriceRevisionPort`
accepts the tenant, Product, SKU, actor and exact last unscoped PriceUpdated
envelope ID. It advances the owner counters and records the corresponding
Index refresh cause inside the same borrowed transaction, without committing
or publishing a substitute event. Contextual prices do not advance this
catalog revision. Absence or failure of either selected write participant
refuses the price command. No database driver or Product/Pricing runtime is
required by the contract. Both projections and writes remain native; there
is no remote cross-database atomicity guarantee.

`ProductPricingReadBindings<T, D, E>` carries the selected catalog, exact
SKU identity, optional native reference and optional revision capabilities
without the Product runtime. The public package also owns the complete
identity request/response validators (tenant, parent, requested SKU order,
uniqueness and page bounds). Host composition can convert its existing
selected Product runtime into this narrower carrier; external read-only
providers do not acquire native write capabilities.
