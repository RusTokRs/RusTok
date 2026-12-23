# Product Crate API Specification

## Public surface

## Public Modules

- `dto`: Product, variant, translation, and catalog data transfer objects.
- `entities`: SeaORM implementation models still exposed for remaining legacy consumers.
- `error`: Strongly typed commerce error variants (`CommerceError`, `CommerceResult`).
- `fulfillment`: Product shipping and fulfillment requirement definitions.
- `migrations`: SeaORM database migrations for product schema and variant definitions.
- `module`: Lifecycle descriptor `ProductModule` implementing `RusToKModule`.
- `rustok-product-ports`: canonical cross-boundary read/write and native collaboration declarations, including generic `ProductTaxonomyPort` and selected `ProductCategoryImageAdminPort`. The runtime `ports` module chooses the concrete borrowed handle/error types in `NativeProductTaxonomyPort`; `ProductTaxonomyPortFactory` remains the native composition seam.
- `services`: Domain services for catalog operations, schema handling, and media references.
  `services::catalog_references` provides tenant-scoped existence and Variant parent
  checks and source Product locking for co-located extensions inside their transaction.
  It returns identity facts or a storage error without exporting ORM models.

## Platform Capability Bindings

- **RusToKModule Implementation**: `ProductModule` in `src/module.rs`
- **Module Slug**: `product`
- **Module Name**: `Product`
- **Module Kind**: `ModuleKind::Optional`
- **Dependencies**: `["taxonomy"]`
- **Permissions**:
  - `PRODUCTS_CREATE`
  - `PRODUCTS_READ`
  - `PRODUCTS_UPDATE`
  - `PRODUCTS_DELETE`
  - `PRODUCTS_LIST`
  - `PRODUCTS_MANAGE`
- **Runtime Extensions**:
  - `ProductRuntimeSelected` typed marker registered into `ModuleRuntimeExtensions`
  - `ProductSeoTargetProvider` registered via `rustok_seo_targets::register_seo_target_provider`
  - `ProductTaxonomyPortFactory` supplied by Distribution when Product and Taxonomy are selected; the host injects the database-bound adapter into Product catalog/schema services; native SSR selects the published catalog/schema and category-image capabilities instead of constructing one
- **Database Migrations**: Sea-ORM migrations defined in `src/migrations/mod.rs` with dependency on `taxonomy` migration sequence.

### Selected identity capability

`rustok-product-ports::ProductVariantInventoryReferenceReadPort` is the narrow
availability-policy read: current tenant, parent Product, SKU identity and
inventory policy, without SKU text or a reservation/visibility guarantee.
`ProductCatalogReadRuntime::with_variant_inventory_reference_read_port` selects
the same authority explicitly; embedded composition uses the Product owner
adapter and external profiles do not invent a local capability. The operation
requires a service grant, deadline and exact tenant/variant admission.

The separate `ProductVariantInventoryTransactionPort` and `ProductInventoryPort`
are declared in the ORM-free public package with host-bound associated types.
`NativeProductInventoryPort` and `NativeProductVariantInventoryTransactionPort`
are native type bindings; Product retains the existing owner lock queries and
maps collaboration failures into CommerceError. The selected runtime exposes
its transaction capability separately; replacing its policy reader clears
the previous transaction binding. Neither contract is a remote transaction.

`ProductCatalogReadRuntime` retains optional `ProductVariantIdentityReadPort` alongside the
selected catalog/schema capabilities. `with_variant_identity_read_port` binds the host's
selected owner explicitly; `variant_identity_read_port` does not reconstruct a local service.
`in_process` registers the same embedded CatalogService; `external` does not invent identity.
`ProductVariantIdentitySnapshot.tenant_id` is required (no serde default or historical backfill).
`validate_variant_identities_response` admits only complete exact ordered tenant/SKU/parent
responses; `validate_product_variant_identity_list_response` checks the bounded selected page
and unique per-parent SKU limits. These are projection validators, not another catalog resolver,
publication/eligibility authorization or distributed reservation. Pricing consumes this selected
capability before tenant-less price-row reads. Remote adapter execution remains unverified.

## FBA execution scope

The current remote adapter implements the three mandatory `ProductCatalogReadPort`
operations listed below. Additional optional read methods have typed unavailable defaults;
the gRPC host supplies SKU identity and both legacy storefront lists from the
same connection. The HTTP list contract is published by `rustok-product-ports`.
Schema reads remain optional. The external catalog host now explicitly binds the typed
Storefront tag RPC; the card details RPC is also typed. Both accept up to 48
already selected public identities and preserve request order. Neither selects a page.
Lists requiring tag names fail with retryable unavailable when the standalone
owner has no Taxonomy provider.
`ProductCatalogCommandRuntime` remains embedded under default host composition.
Some admin paths construct local services directly. The
[coverage inventory](docs/implementation-plan.md#fba-deployment-scope-review-2026-11-06)
is the scope of the present claim, not all Product API entries in this document.

`rustok-product-ports::ProductPricingPort` declares the generic lifecycle; `NativeProductPricingPort` and bootstrap interfaces taking `DatabaseTransaction` are native
transaction-participant contracts. Their signatures are not remotely callable. Published
contract types currently live here. The [FBA target](../../../docs/backend/module-backend-implementation.md#remote-fba-module-layout)
moves them into `rustok-product-ports` with a runtime-independent build.

## Domain Collaborations

- **Taxonomy**: Product categorization, hierarchical taxonomy tree bindings, and storefront breadcrumbs. Distribution selects the native adapter through `ProductTaxonomyPortFactory`; native SSR category directories, effective forms, category-filtered catalog lists/facets, and tag-name reads consume the injected provider.
- **Pricing Collaboration**: Transaction-aware initial price creation, base-price replacement, cleanup, and tenant/parent-scoped catalog projections via `rustok-product-ports::ProductPricingPort`. The selected Product owner supplies `ProductVariantPricingReferencePort`, which checks SKU/parent identities and locks in the caller transaction. Concrete native handle/error aliases remain at the owner boundary. Write calls forward the initiating actor and share the host-selected transactional Events writer; Pricing emits a validated `PriceUpdated` event for each persisted initial/replacement row in the same transaction. Product/Variant lifecycle events cover complete base-price clears and price-row deletion. Co-located direct Pricing base-price writers use `services::catalog_references::record_catalog_base_price_change_in_tx` with the locked Variant and exact `PriceUpdated` envelope to advance the catalog predecessor and refresh ledger atomically.
  Search's native base-price batch accepts up to 256 exact SKU/parent pairs
  for one tenant and optional channel, in the caller's transaction. Existing
  providers may use the default per-Product adapter; the native Pricing
  provider verifies all parent identities in one owner read. This is not an
  effective price quote.
- **Inventory**: Tenant-scoped available-quantity projections plus transaction-aware initial
  inventory provisioning, SKU synchronization and guarded cleanup. Every projected level must
  resolve to a location owned by the requested tenant; missing/foreign bindings fail closed.
- **Flex**: Custom fields and dynamic attribute schemas attached to product aggregates.
- **Brand**: Product owns `product_brands`. New or replaced nonempty associations require a selected `rustok-brand-ports::BrandReferenceReadPort<Tx>` proof of the exact active tenant identities in the same native Product transaction. The pure contract does not import Brand runtime or storage. No Brand proof is needed to clear associations or omit them from an update. Required `brand.deleted` delivery invokes the selected native Product lifecycle authority; it cleans only matching tenant links, retains or deterministically promotes primary, advances Product revision and the existing Index refresh ledger, and is idempotent. Remote Product lifecycle and legacy dangling-link repair remain open.
- **Events** publishes catalog lifecycle events through `rustok_core::events::TransactionalEventBus` in the owner transaction. Product Index captures causal metadata in Product and publishes through the configured writer. The standalone daemon uses the admitted PostgreSQL journal when bound, and otherwise uses Outbox before the cutover starts.
- **SEO & Translation Targets**: Implements targets for search engine optimization and multi-locale translation engines.

## Minimum Contract Set

- `ProductStructuralReferencePort`: Storage-neutral exact Product/tenant and SKU-parent reference plus source-group lock. Selected native owner binding shares the Bundle or Relations caller transaction; nonlocking references retain declared native foreign-key enforcement. No remote transaction promise. Listing uses the separate portable exact SKU identity read and validator.

- `ProductCatalogCommandPort`: Core mutating command execution (create, update, publish, archive, delete products and variants) and selected-owner axis planning.
- `ProductCatalogReadPort`: Read projections for admin and storefront consumers (`read_product_projection`, `read_variant_product_projection`, `list_published_products`).
- `ProductCatalogReadPort::load_storefront_product_card_details`: bounded post-page read for
  at most 48 unique product IDs in one public channel. It preserves input order, rejects the whole batch
  if tenant/publication/channel visibility changed, reuses the owner media and Pricing projections, and
  checks visibility and details in one Product-side read snapshot. No gRPC operation is provided.
- The typed filtered storefront list counts and fetches in one Product read snapshot, together with
  Product-owned card data, embedded category reads and native Pricing. Tag names are resolved after
  commit for the selected attachment IDs. This is not a multi-request or external-store snapshot.
- Public Product list and detail copy selects the requested locale or current site default, never
  an arbitrary stored locale. In public detail, absent descriptions and SEO text inherit
  from the default independently; a stored empty string remains exact. The projected translation
  entry is for presentation, not an exact-locale edit snapshot.
- Product catalog faceting reads definitions, labels, selected attribute filters, totals and buckets in
  one PostgreSQL read-only repeatable-read transaction. Embedded Taxonomy shares that transaction;
  the contract does not promise a shared snapshot with external stores or Index.
- `ProductCatalogSchemaReadPort` & `ProductCatalogSchemaWritePort`: Custom attribute schemas, faceted search metadata, and dynamic forms.
- `ProductMediaReferencePort`: Media lifecycle tracking, release workflows, and reference audit.
- `ProductShippingProfilePort`: Fulfillment requirements and shipping classification.

### Input DTOs/Commands

- `CreateProduct`: Product name, slug/handle, category assignments, description, initial variant specifications.
- `UpdateProduct`: Partial product metadata updates, status changes, publication controls.
- `CreateVariant`: SKU, option combinations, weight, dimensions, initial pricing and inventory attributes.
- `UpdateVariant`: Variant updates including barcode, status, and attribute assignments.
- `ProductBrandInput` / `ProductBrandResponse`: Product brand assignment DTOs specifying `brand_id`, `is_primary`, `role` (e.g. `manufacturer`, `collaboration`), and `position`.
- `ProductProjectionRequest`: Request for single product projection by ID, slug, or locale.
- `VariantProductProjectionRequest`: Request for product projection resolved via variant ID.
- `PublishedProductsRequest`: Storefront query for published catalog items with pagination and sorting.

### Domain Invariants

- **Non-Empty Variants**: Every product aggregate must contain at least one variant (`NoVariants`).
- **Variant Preservation**: Deleting the only remaining variant of a product is prohibited (`CannotDeleteOnlyVariant`).
- **Publication Safety**: A published product cannot be hard-deleted directly (`CannotDeletePublished`); it must first be unpublished or archived.
- **Handle Uniqueness**: Product handle/slug must be unique per locale across the tenant (`DuplicateHandle`).
- **SKU Uniqueness**: Variant SKU must be unique across the tenant catalog (`DuplicateSku`).
- **Inventory Ownership**: Inventory quantity remains Inventory-owned; quantity-only variant patches use `expected_inventory_quantity` and do not write ProductVariant or advance its business/Index revisions.
- **Monetary & Measurement Bounds**: Non-negative decimal validation for prices, compare-at amounts, weights, and dimensions.
- **Brand Associations & Primary Brand Invariant**: Products can be associated with multiple brands. When multiple brands are assigned, exactly one must be designated as primary (`is_primary = true`). If a single brand is assigned without explicit designation, it defaults to primary. Enforced by unique constraint `uq_product_brands` and partial unique index `uq_product_brands_primary` at the database level.

### Events / Outbox Side Effects

- `DomainEvent::ProductCreated { product_id }`
- `DomainEvent::ProductUpdated { product_id }`
- `DomainEvent::ProductPublished { product_id }`
- `DomainEvent::ProductDeleted { product_id }`
- `DomainEvent::VariantCreated { product_id, variant_id }`
- `DomainEvent::VariantUpdated { product_id, variant_id }`
- `DomainEvent::VariantDeleted { product_id, variant_id }`
- `DomainEvent::PriceUpdated { variant_id, product_id, currency, old_amount, new_amount }`
- `DomainEvent::ProductAttributeValuesChanged { product_id }

### Errors / Failure Codes

- `CommerceError::ProductNotFound(Uuid)`: Target product does not exist.
- `CommerceError::DuplicateHandle { handle, locale }`: Slug conflict within the specified locale.
- `CommerceError::DuplicateSku(String)`: SKU conflict across products/variants.
- `CommerceError::Validation(String)`: Input validation failure.
- `CommerceError::Conflict(String)`: Concurrency revision conflict or invalid state transition.
- `CommerceError::NoVariants`: Attempted to save or finalize a product without variants.
- `CommerceError::VariantNotFound(Uuid)`: Target variant does not exist.
- `CommerceError::ImageNotFound(Uuid)`: Target product image does not exist.
- `CommerceError::CannotDeleteOnlyVariant`: Guard against leaving an aggregate variant-less.
- `CommerceError::CannotDeletePublished`: Guard against deleting active storefront items.
- `CommerceError::Database(DbErr)`: Underlying database error.
- `CommerceError::Core(CoreError)`: Platform core failure.
- `ProductPublicError`: Transport-safe error mapping for external consumers.

## Variant-axis policy and initial selection

`BindSchemaAttributeInput` and `BindCategoryAttributeInput` accept optional typed
`variant_axis_policy` (`forbidden`, `allowed`, `required`) and `default_variant_axis` patches.
Omission preserves an existing binding; a new binding defaults to `forbidden`/`false`. Allowed
and required policy requires an active `select` definition with `variant`/`both` scope. A
forbidden policy cannot retain a true default hint. Effective form reads expose the definition
scope and effective policy/default/source; malformed policy/clone state is an error.

Policy-affecting schema/category writes validate effective inherited descendants under the
schema transaction fence before committing. `CommerceError::VariantAxisPolicyConflict` carries
bounded typed UUID violations and `has_more`; the schema-write port uses
`product.variant_axis_policy_conflict` with bounded safe diagnostics, mapped by Commerce GraphQL
to `PRODUCT_VARIANT_AXIS_POLICY_CONFLICT`. Refusal does not reconfigure or delete existing SKUs.
The current general-purpose port envelope conveys diagnostics in its curated message; this is
not yet the structured preview/reassignment contract for existing-axis reconfiguration.

`CreateProductInput.variant_axes` and assignment-bearing `variants` use the existing atomic
create/receipt boundary. Sparse selected tuples are valid; there is no implicit Cartesian
expansion or temporary axis-less default SKU. Variant UUIDs remain cross-owner identities.
Product typed EAV writes accept only `product`/`both` scope, not variant-only definitions.

See [Known Limitations / Pending Implementation](README.md#known-limitations--pending-implementation)
and the [implementation plan](docs/implementation-plan.md#variant-axis-continuation-2026-10-29)
for source-only verification, unsupported/unverified writers and remaining rollout work.

## Existing-axis planning/application

- `ProductCatalogCommandPort::preview_variant_axes(context, product_id, input)` returns
  `VariantAxesPreviewResponse` under read call policy, without a receipt or persisted changes.
- `SetVariantAxesInput` adds optional `expected_state` and full target `reassignments`
  (`VariantAxisReassignmentInput` / `VariantAxisValueInput`); absent/empty fields retain old
  serialization. The existing `set_variant_axes` still returns `Vec<VariantAxisConfigResponse>`.
- `VariantAxesConflictKind` and bounded conflict/variant response DTOs expose missing/duplicate/
  unexpected assignments, disallowed values, duplicate combinations and multiple defaults.
- `product_catalog_command_error_is_terminal` classifies only known nonretryable owner business
  decisions; admission/key/context/infrastructure failures are not settlement proof.

The [owner contract](docs/variant-axis-reconfiguration.md) specifies fingerprints, locks,
nonnegative staging, stable IDs, transport mapping, client recovery and unexecuted runtime gates.

## Admin combination projection

The [bounded combination browser](docs/variant-combinations.md) reuses configured allowed values,
complete saved SKU membership and the existing Product/Variant create commands. It adds no
backend command/receipt schema, inventory operation or automatic Cartesian materialization.
Local selection is not owner admission or stock availability. Both admin clients have source
implementations; compilation, mounted behavior and all added test execution remain open.

## Standalone SKU caller recovery

The existing `create_variant` command and stored response remain authoritative. Native/GraphQL
admin adapters keep deployed `create_product_variant` caller framing and complete frozen input
under the existing receipt. No new Product revision acknowledgement or receipt schema is added.
Next and Leptos caller journals are recovery state, not a second catalog source of truth. See
[scope, full-request replay and unexecuted gates](docs/variant-axis-reconfiguration.md#standalone-sku-creation-and-recovery).

## Attribute and option definitions

`ProductCatalogSchemaReadPort::read_attribute_lifecycle(PortContext, AttributeLifecycleRequest)`
returns a bounded `AttributeLifecycleWorkspace` with optional archived definitions, exact-locale
copy/options and advisory `AttributeReferenceImpact`. Missing parent returns an empty selected
projection; missing option retains its actual parent/options but has null impact, never the
parent's impact. Overflow/unsupported capability is unavailable, not an empty/truncated list.

`ProductCatalogSchemaWritePort::update_attribute_definition(PortContext, UpdateAttributeDefinitionInput)`
uses the existing schema receipt ledger. Actions `update`/`archive`/`restore` retain UUID/code/type/
scope/localization and all assignments/links. `expected_state` is a lowercase SHA-256 projection
fingerprint, not a monotonic or Product revision; `locale` must equal the frozen context locale.
`AttributeDefinitionResult` records acknowledgement or `stale`/`in_use`/`inspection_limit`/
`not_found`/`parent_archived` refusal. Only presentation fields and complete exact-locale copy are
mutable; archival never prunes references and restore never cascades. Detailed semantics, resource
bounds and unexecuted gates: [ADR §10c](../../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md#10c-attribute-and-option-definition-lifecycle).

### Lightweight Pricing identity projection (2026-10-29)

- `ProductVariantIdentityReadPort`, implemented by `CatalogService` and called by
  Pricing's in-process read provider; this is separate from public Product visibility.
- `ProductVariantIdentitiesRequest`: optional expected Product UUID, 1–256 unique
  non-nil Variant UUIDs; complete ordered results or a typed refusal, never omission.
- `ProductVariantIdentityListRequest`: at most 48 previously selected Product UUIDs;
  at most 256 SKU identities per Product, with an overflow probe.
- `ProductVariantIdentitySnapshot`: canonical Product/Variant UUIDs only. Tenant
  filters and Product membership remain Product-owned; no mutable SKU string is a key.
- Price, stock, attribute tuples, localized copy and customer eligibility do not move
  into this projection. Reads require the caller's typed context and deadline.

## Inventory source caller continuation (2026-11-02; source only)

Both fresh Bootstrap calls and both guarded Product/Variant deletion calls explicitly forward
current `actor_id` to Inventory. Inventory alone publishes retained UUID/positive source revision
and retained tombstone on that same caller transaction. Product revisions, causal roots and
refresh ledger remain independent; they are not Inventory authority. Bootstrap/deletion APIs
now require non-nil current actor, never a saved actor fallback. Generic Inventory Index and full
operator/client recovery remain pending; [owner packet](../rustok-inventory/contracts/evidence/source-delivery-source.json).

### Storefront product media order

Product detail returns the full ordered product gallery. The catalog-card image
and SEO lead image use the first attachment by Product position, breaking ties
by attachment UUID for older data. To set the cover, upload through Media and
attach its asset ID at position zero, or submit the full existing attachment ID
order with the desired cover first. Neither operation copies the asset or
adds a separate cover flag. Variant selections do not imply variant-specific
imagery under this contract.

Browser-facing GraphQL and native storefront reads resolve the legacy image
identifier through the selected Media public-image provider. They use an
owner-supplied public URL (including Media’s checksum-bound image route),
not a storage key or a synthesized versioned path. If Media cannot resolve a
deliverable image for that tenant, the corresponding photo is omitted by the
storefront without changing Product’s persisted order.

### Variant photo selection

Variant reads expose nullable `image_id` (`imageId` in GraphQL), the ID of an
attachment already in the same Product's gallery, not a Media asset ID.
Variant updates reuse the owner revision and write receipt: omit the field to
preserve the current choice, set it to an attachment UUID, or send null to use
the Product cover. Removing an attachment clears every dependent Variant in
the same Product transaction. Variant images share the gallery's Media
retention, visibility and delivery path; no additional Media reference is held.

### Category placement and move

- `ProductCatalogSchemaReadPort::read_category_placement` returns the live Product
  category parent and sibling position. `read_category_move_snapshot` additionally
  returns the positive canonical ownerRevision and the exact ordered destination sibling
  IDs (excluding the moving category). The snapshot is read from one repeatable-read view.
- `ProductCatalogSchemaWritePort::move_category` requires the observed parent/position,
  ownerRevision, destination parent and exact ordered destination sibling IDs. It acquires
  the Product schema fence and Taxonomy hierarchy/owner locks before comparing them,
  rejects stale placement, ABA and changed destination sibling membership/order, then
  validates effective schema policy impacts and commits the scoped Taxonomy move, events
  and receipt. Taxonomy advances the owner revision for every category whose placement
  actually changes; unchanged placements do not advance.
- Commerce GraphQL exposes `catalogCategoryPlacement(tenantId, categoryId)`,
  `catalogCategoryMoveSnapshot(tenantId, categoryId, destinationParentId)` (products:read)
  and `moveCatalogCategory(idempotencyKey, input)` (products:manage). For the snapshot,
  omitted destinationParentId means the current parent, null means root, and a UUID selects
  that parent. The mutation input carries categoryId, expectedParentId, expectedPosition,
  expectedOwnerRevision (positive decimal text), expectedDestinationParentId,
  expectedDestinationSiblingIds (exact ordered list), parentId and position. A null parent
  means root. The mutation returns categoryId, parentId and position. Selected capability
  unavailability is not a local fallback.
- Native UI transport, remote profile and runtime verification remain pending.

### Category localized copy

- `catalogCategoryCopy(tenantId, categoryId, locale)` requires products:read and delegates to the selected Product schema read port.
- `updateCatalogCategoryCopy(idempotencyKey, input)` requires products:manage and delegates to the receipt-backed owner write port. Input contains categoryId, locale, expectedOwnerRevision, name, slug and optional description (null/omitted clears).
- Both return categoryId, canonical locale, ownerRevision as positive decimal text and optional exact-locale copy. Absent copy is null, not fallback. The operation does not change hierarchy, presentation, Product SEO or assignments.
- Native transport, remote capability, client controls and runtime verification remain pending.

### Category SEO authoring

- `ProductCatalogSchemaReadPort::read_category_seo` reads the exact locale and opaque aggregate revision, even when no SEO copy exists.
- `ProductCatalogSchemaWritePort::update_category_seo` replaces both fields of one locale using the observed resource revision, with receipt-backed authorization and PostgreSQL owner serialization. Blank/null clears a field; clearing both removes the locale row. The installed SEO revision trigger and existing category event/Translation journal are reused.
- Commerce GraphQL `catalogCategorySeo(tenantId, categoryId, locale)` requires products:read; `updateCatalogCategorySeo(idempotencyKey, input)` requires products:manage. Both return categoryId, locale, opaque resourceRevision and optional exact-locale copy. The mutation input contains categoryId, locale, expectedResourceRevision, metaTitle and metaDescription (omitted/null/blank clears each field). No fallback, Taxonomy copy changes or SEO-module override writes.
- Native transport, effective SEO projection and PostgreSQL runtime verification remain pending.

### Category deletion dependency preflight

`ProductCatalogSchemaReadPort::read_category_delete_preflight` is an advisory PostgreSQL-only
read requiring products:manage. It returns typed known Product and Taxonomy dependency kinds,
not a deletion permit; the final command must recheck under owner locks and coordinate external
capability cleanup. GraphQL/Native exposure remains pending; the embedded command below rechecks these facts.

### Conservative category leaf deletion

`ProductCatalogSchemaWritePort::delete_category` is receipt-backed and requires products:manage.
It compares positive owner revision and observed parent/position, refuses known Product and
Taxonomy dependencies, and uses the caller transaction to remove membership and canonical leaf,
compact siblings and record Product/Taxonomy/Flex deletion evidence. The native adapter requires
mod-flex and PostgreSQL storage. Route history is removed by canonical hard deletion; public
redirect/tombstone policy, external consumers, runtime tests and mounted APIs remain pending.
