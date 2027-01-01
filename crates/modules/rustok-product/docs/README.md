# `rustok-product` Documentation

`rustok-product` — default catalog submodule of the `ecommerce` family.

## Purpose

See [attributes, options and variants](../README.md#attributes-options-and-variants)
for the catalog vocabulary and [variant axis delivery](implementation-plan.md#variant-axis-delivery)
for the remaining work.

- product catalog;
- variant axes, attribute options, variants, translations and publishing;
- taxonomy-backed product tags via shared `rustok-taxonomy` and product-owned relation `product_tags`;
- product-owned migrations; the historical field-definition cache-generation trigger
  shares the DDL from `flex::cache_generation`. The global inventory retains its explicit
  generation-table prerequisite. Isolated Product migration fixtures may omit that
  shared table; rollback removes donor triggers even if the singleton table is absent;
- `ProductModule`, `CatalogService`, module-owned admin UI package `rustok-product/admin` and module-owned storefront UI package `rustok-product/storefront`.

## Product photo viewer

The Product storefront owns the full-size photo viewer on both web hosts.
Opening it starts at the displayed photo (whether selected manually or by
SKU). Previous/next and keyboard navigation stay inside the viewer; they do
not select a SKU, change the gallery selection, or write buyer state.
Displaying a photo uses the existing Product-authorized Media delivery URL.
The viewer does not require Cart, Pricing, SEO, or Page Builder to be enabled
and does not create a separate image endpoint.

## Checkout after adding a product

When Cart confirms an addition for the current buyer and exact selected SKU,
the Product storefront can link to checkout from that confirmation. It uses
Cart's checkout URL for the confirmed active Cart, not an old URL reference
or a quote identifier. The link disappears if the buyer or Cart scope changes,
the add is uncertain, or Commerce checkout is unavailable. It does not add
another line, change checkout state, place an order, or open payment.

## Selected SKU availability

The storefront shows availability only for the exact selected SKU, using
Product's current inventory projection and backorder policy independently of
the price quote. The indicator distinguishes sufficient stock, a shortfall
under a restrictive policy, no stock, and an item available to order beyond
physical stock. It does not disclose inventory counts, reserve inventory, or
promise a delivery date. Cart still revalidates the selected quantity when
adding a line.

## Quantity controls

The Product buyer accepts direct quantity entry or a one-unit step in either
direction. Both use the same positive GraphQL Int bound and the same edit
path as manual input, retiring an earlier quote without writing to Cart.
Decrementing stops at one; incrementing an invalid input deliberately
recovers to one. The stepper does not clamp to a stock snapshot: availability,
backorder policy and Cart admission still decide what can be purchased.

## Product detail sections

When both the localized description and the public specifications exist,
the Product storefront enhances their two linked sections into tabs.
Without JavaScript both sections remain rendered with ordinary fragment
links. The existing description and specification fragments still open
the matching panel; using the tabs does not write the buyer URL or change
the selected SKU, quote, quantity or Cart. A lone section remains a normal
section; blank or non-public content does not create a tab.

## Product detail breadcrumbs

The Product storefront renders a locale-aware trail from Home and Catalog to
the current item. The optional category link uses the Product's exact primary
category only when its ID resolves to a public Catalog filter option. The
owner-provided label stays one link, even if it already describes a category
path. No category links are inferred from the referrer or from the buyer's
filters. Breadcrumb destinations do not carry buyer or checkout context; the
separate back-to-catalog control still handles discovery state.

## Same Brand on product details

The Product storefront may show up to eight other published catalog items
for the viewed Product's single primary Brand, using the same tenant, locale
and channel as the detail. The Brand must be active and both capabilities must
be enabled. Membership uses existing Product brand assignments, not vendor
text or purchase history. The optional rail suppresses prices and never copies
buyer selectors into card links. A missing Brand, unavailable read, or empty
result leaves the Product detail unchanged.

## Variant image swatches

On the storefront, an eligible option button can show a thumbnail from the
Product gallery. The option uses an image only when every SKU compatible
with the other selected options points to the same deliverable attachment.
A missing or ambiguous assignment remains a text option. The thumbnail
never substitutes the Product cover and does not change which combinations
are available or how the buyer selects and prices a SKU.

## Product share links

The storefront shares Product identity, not the current browser address or
buyer state. The link uses the current storefront locale and contains only the
published Product identity and, if the option selection identifies one exact
SKU, that variant's identity. An incomplete selection shares the Product alone.
The link does not transmit quantity, currency, price-list selection, discovery
filters, or Cart, checkout, payment and order references. Opening the link
runs the normal owner and channel admission again; it neither imports the
sender's quote nor writes to the recipient's Cart.

## Public SEO cover

The first Product gallery attachment (position, then attachment ID) is the
cover for public route metadata and image sitemaps. Product resolves it through
the shared Media public-image capability used by both storefronts. The result
feeds Open Graph, Twitter and Product JSON-LD, keeping localized attachment alt
text and Media dimensions and MIME type. A missing, refused, or unavailable cover
does not emit a synthetic catalog URL. SEO still applies its existing explicit
overrides and configured default social image. Authoring continues to receive
the Media asset reference through the separate SEO descriptor contract.

For Channel-scoped SEO routes, the selected language policy restricts
handle lookup, single/batched metadata and alternate links to the exact
admitted candidates. Attachment alt copy uses the selected effective
locale's configured chain, not generic image fallback from a disabled
language. Authoring and independent sitemap scans retain their inventory;
persisted scoped sitemap generation is a separate cutover.

## Product translation journal

The nine active Product translation providers expose tenant-scoped commit
positions instead of identity sequences allocated at insert time. Product,
Variant, Image, Attribute, Attribute Schema, Category Form, Attribute Value,
Variant Attribute Value, and Category SEO share one PostgreSQL tenant head.
A transaction writing several journals does not acquire allocator locks in
different orders. Each target reads its own journal and may have gaps in its
positions. Progress and bounded change pages use the same positions. A valid
old checkpoint restarts the retained journal so previously skipped changes
can be observed.

Apply Product migrations `m20261208_000052_order_product_translation_change_commits`,
`m20261208_000053_order_product_child_translation_change_commits`, and
`m20261208_000054_order_product_schema_translation_change_commits` in order
in a maintenance window before enabling the new readers. Drain older
inventory readers before persisting versioned checkpoints. The legacy Option
journal was retired; current option labels are fields of the Attribute provider.

Product translation preflight checks the merged target with the same input
rules as the exact-locale writer. A new locale requires a reviewed handle.
Preflight checks the saved, trimmed handle for collisions in the same tenant
and locale; the database unique index remains authoritative during a write.
The description is scalar text. Typed Richtext requires a separate owner
storage and API migration; translation does not convert it to HTML.
Variant titles and Image alt text are optional and limited to 255 Unicode
characters after trimming. A whitespace-only patch clears the exact value;
coverage counts it as absent while the change feed records the update.
Category SEO distinguishes an empty target from an overlong title or
description. Product and Variant attribute-value preflight checks the same
effective category rules as the writer, including overrides. The writer
rechecks those rules under lock. These text targets reject embedded NUL
characters before writing.

## Scope

- `rustok-product` owns module-owned admin/storefront UI packages, native `#[server]` internal paths and product-owned GraphQL contract types; the umbrella `rustok-commerce` remains the ecommerce composition layer, but does not mask the product owner boundary.
- The filtered Storefront catalog list uses a single host-selected Product read
  port through Query Graph Direct. Leptos and Commerce GraphQL use that same
  binding rather than reconstructing an embedded owner on failure. In Product,
  the typed list port applies the remaining request deadline to transaction-local
  PostgreSQL statement timeouts; a cancelled read returns a retryable timeout instead
  of a partial page. The SQL budget reserves one quarter of the caller budget
  (bounded to 1–500 ms) for unwind and delivery of the typed owner error.
  The PostgreSQL Flex projection regression observes real Product relation locks
  for the publication first-page fast path, nonzero-offset bucket seek and
  filtered count, through embedded and standalone gRPC reads, and checks typed
  timeout, lock cancellation and exact page recovery.
  Tag names are resolved after commit with the remaining budget.
  See [the M7 verification boundary](../../rustok-index/docs/m7-product-storefront-parity-gate.md#product-owner-sql-cancellation).
  The [planned shared PostgreSQL comparison](../../rustok-index/docs/implementation-plan.md#shared-postgresql-joins)
  must preserve this typed result and owner visibility. Current sorting uses
  publication or creation time. The [same-variant price example](../../rustok-index/docs/implementation-plan.md#one-product-one-matching-variant)
  is a proposed test case outside the public sort contract.
- Selecting Direct for catalog reads leaves Product refresh capture in place.
  The [M9 write comparison](../../rustok-index/docs/implementation-plan.md#product-write-cost)
  measures transaction cost, row counts and tenant lock waits. Verify all
  consumers and recovery paths before retiring any optional work.
- Storefront catalog filters, sorting, and pagination are carried together in
  `StorefrontProductListQuery`; transports construct this owner query instead
  of passing page controls as an independent positional service contract.
- Product CRUD in the admin UI has been moved out of `rustok-commerce-admin`
  into the module-owned route `product`; native server functions are the monolith/hydrate selected path,
  and GraphQL is maintained in parallel without returning ownership to the umbrella `rustok-commerce`;
- The generic GraphQL roots `product` / `storefrontProduct`, which are still used by
  module-owned product UI packages, are considered a catalog-authoritative surface:
  `variants.prices` in them remains a compatibility snapshot without explicit
  currency/region/price-list/channel resolution and must not be treated as a
  pricing source of truth alongside `adminPricingProduct` / `storefrontPricingProduct`;
- Module-owned `rustok-product/admin` and `rustok-product/storefront` are now also
  synchronized with this split: the UI no longer shows generic catalog
  `variants.prices` as resolved price, but keeps a separate pricing-module preview
  hook for `adminPricingProduct` / `storefrontPricingProduct`; admin list/status/filter,
  shipping-profile, pricing-preview and pricing deep-link helpers live in
  framework-agnostic `admin/src/core.rs` (including `SelectedProductSummaryViewModel`),
  admin GraphQL operations go through the module-owned facade `admin/src/transport.rs`,
  and the Leptos render/effect adapter is isolated in `admin/src/ui/leptos.rs`;
- The storefront FFA slices have moved route/query normalization, typed fetch request shape,
  shell copy, selected-product view-model composition, selected-card labels/empty
  state, catalog rail presentation, pricing/seller labels, pricing-context
  sanitization/defaulting and pricing deep-link state into `storefront/src/core.rs`;
  native/GraphQL storefront fetch paths are structured as `storefront/src/transport/`
  adapters, and Leptos `ProductView`/`SelectedProductCard`/`CatalogRail` live in
  `storefront/src/ui/leptos.rs` as a thin host-context/render layer over
  prepared core state;
- Product DTOs, product ORM entities, and Product errors are owner-local.
  Pricing ORM projections and atomic price lifecycle operations come
  from the consumer-owned `ProductPricingPort` port boundary; Product does
  not depend on `rustok-commerce-foundation` or foreign pricing persistence.
  The server attaches the Pricing adapter to its embedded Product read and
  command runtimes when Pricing is compiled. Commerce's embedded catalog
  fallbacks use the same adapter. Price mutations participate in the Product
  transaction, and a host-selected external runtime keeps its own provider.
  The catalog-card `priceFrom` summary resolves channel precedence per SKU
  and currency in Pricing before taking the product minimum; one SKU's
  channel price must not suppress another SKU's eligible unscoped price.
  Equal minima are ordered by stable SKU and price identities. Mixed eligible
  currencies without a requested currency produce no summary.
  Product checks Pricing and Inventory response identities against its tenant-filtered request
  before projecting data or completing write receipts. Foreign SKU/Product identities, duplicate
  base prices and wrong requested card currencies are provider invariant failures; legitimate
  missing entries and existing inventory fallback semantics remain unchanged. Focused source
  regressions are authored, not executed.
- FBA boundary is published as `ProductCatalogReadPort` / `product.catalog_read`.
  Registry `contracts/product-fba-registry.json`, static matrix,
  no-compile runtime contract smoke, source-locked runtime fallback smoke, and
  the live PostgreSQL in-process port fixture maintain status `boundary_ready`;
  the composed `rustok-ai` consumer has live unavailable/deadline fallback
  evidence. `transport_verified` remains closed because Commerce checkout is a
  hard dependency and no external Product adapter has live execution evidence.
- Public Product handle lookup tries the requested locale, then the configured fallback
  locale, then other locales in lexicographic locale order (stable Product/translation
  IDs break ties). Tenant, publication and channel visibility checks still apply before
  selecting a candidate. SEO canonical and alternate routes encode handles as query values;
  legacy /products/{handle} routes decode UTF-8 path segments exactly once without treating
  a literal plus as a space. Saved handles and historical slug generation are unchanged.
  Invalid predecessor rows in the Product Translation journal fail closed instead of silently
  appending a replacement change. Focused regressions are authored, not executed. A tags-only edit with no submitted translations chooses the
  lexicographically first stored Product locale; supplied translation order retains
  precedence. This avoids unspecified database row order on both backends.
- Product create, update, and attached-value metadata writes normalize authored channel slugs
  using Unicode edge trimming, ASCII lowercasing, and deduplication. Invalid entries, slugs
  longer than 100 UTF-8 bytes, and arrays exceeding 1024 entries are rejected. Only an absent
  visibility key or an explicit empty allowlist is unrestricted. The strict decoder is shared
  by native storefront and Index. PostgreSQL list, facet, and SEO queries share the validity
  predicate used by the metadata write trigger. SQLite's query predicate implements the same
  persisted-value contract.
- Apply Product migration `m20261202_000050_enforce_product_channel_visibility` in a
  maintenance window before deploying code that calls the PostgreSQL validator. The migration
  replaces the lossy normalization trigger with validation on inserts and metadata updates.
  It leaves existing rows intact. Historical invalid metadata fails public admission and can
  be repaired by an explicit Product metadata write. Other column updates can proceed.
  Earlier normalization may already have removed restrictions, so an empty allowlist alone
  cannot establish the original intent. Use authoritative business records for recovery.
- Product owner metadata (`tags`, `shipping_profile`, `shipping_profile_slug`,
  `channel_visibility`) is excluded from effective Flex custom-field definitions in
  embedded, projected, and port-selected schema reads. An attached-field command
  cannot alter or delete these keys even when a conflicting definition exists.
  Catalog metadata projections accept localized values only for currently active
  localized custom fields; stale locale rows cannot override owner metadata or
  suppress a valid fallback locale. Conflicting definitions and historical values
  are not physically deleted by a read. Source regression coverage is unexecuted.
- Product editorial revision refusal classification requires the complete owner
  message, not a matching substring in arbitrary validation text. The shared public
  error and command-port classifiers retain their existing codes for genuine conflicts.
  SKU revision refusals additionally require two distinct, canonically encoded positive
  i64 revisions, using the same parser as SKU write admission. Noncanonical or equal
  revisions remain ordinary validation errors in the public and command-port mappings.
  Product editorial revision advancement rejects a nonpositive predecessor.
  Focused source regressions for these changes were authored but not run.
- Canonical vocabulary and attach semantics for product tags live in
  `rustok-taxonomy` + `product_tags`, and the public contract uses a first-class
  `tags` field instead of legacy `metadata.tags`.
  For catalog reads, `StorefrontProductListQuery.tag_id` matches an exact
  Product tag attachment within the current tenant, never a translated label.
  It intersects publication, channel and other catalog filters before paging
  and affects facet counts. Empty pages still attest the applied tag; the
  non-serving Index shadow rejects tag filters rather than approximating them.
- Shipping profile for product and variant now has a first-class typed surface in
  product DTO (`shipping_profile_slug`) and typed persistence in
  `products.shipping_profile_slug` / `product_variants.shipping_profile_slug`; metadata-backed
  `shipping_profile.slug` remains only a backward-compatible normalization form for old
  read/write-path consumers.
- Multivendor foundation now also starts at the product boundary: the create/update/read contract
  includes nullable `seller_id`, which is the canonical seller identity key for downstream
  cart/order/fulfillment orchestration; merchandising/display fields like `vendor` must not
  be used as seller identity.
- Effective shipping profile for deliverability is resolved as
  `variant.shipping_profile_slug -> product.shipping_profile_slug -> default`, and omission
  of the first-class field on the write-path must not overwrite an existing typed binding/compatibility
  normalization.
  Both admin clients expose the variant override when editing an existing SKU; sparse updates
  preserve an omitted binding and an explicit clear restores Product-level/default resolution.
- Product commands validate new Shipping Profile assignments, including initial
  Variant overrides, through `ProductShippingProfilePort`. The provider checks
  the tenant's active profiles in the Commerce-owned registry. Validation runs
  on first command execution, not on completed receipt replay; Product does not
  query the Commerce registry directly.

## FBA deployment coverage

The public ports and implementation remain in one Product crate. The separately packaged
catalog service exposes the three base catalog projection RPCs, the storefront variant
projection used by Cart, and the two SKU identity RPCs.
Selecting it also supplies Pricing's identity reader. Commands and some admin paths
remain embedded. Schema, storefront facets and other optional read capabilities are still
open. Loopback conformance covers the transport separately from mounted business parity.

The standalone publishing process uses one Events writer for commands and Index
refreshes. It attaches to a bound PostgreSQL journal and uses Outbox before the
first journal initialization. Startup refuses publication while the checkpoint is
waiting for broker admission. See the
[standalone delivery contract](../README.md#schema-preflight).

See the [current limitations](../README.md#known-limitations--pending-implementation),
[coverage inventory](./implementation-plan.md#fba-deployment-scope-review-2026-11-06)
and [native transaction contract](./product-lifecycle-collaboration.md#atomicity).

## Native catalog attributes

- `product_attributes` is the unified reference for ecommerce attributes.
- `catalog_categories` stores structural, collection and virtual categories; `products.primary_category_id` determines product form only through structural category. Deferred PostgreSQL constraint triggers reject parent cycles and require `catalog_category_closure` to remain the exact tenant-owned ancestry projection at commit.
- Both admin category forms send `structural` by default. Root creation leaves the parent empty,
  while subcategory creation sends the selected parent ID with the same kind.
- `product_attribute_schemas` are optional reusable templates, and category bindings/groups provide inheritance, clone snapshot, custom and local override scenarios.
- `product_categories` stores additional navigation/storefront bindings and does not change the product form.
- Values live in typed product/variant attribute value tables; localized labels and text-like values are in translation tables.
- Product-level values are read and modified through an owner-owned typed read/patch contract: an omitted attribute does not change, `clear` deletes the value, an empty multiselect clears the value, options and effective schema are validated before transactional write, and detached values are preserved and returned with a separate marker.
- Detached values are displayed in the product admin as a separate review block and are cleared only through the owner-owned `clear_detached_product_attribute_values`; the service verifies that each deleted attribute is indeed outside the current effective schema, build-profile-selected native `#[server]` and GraphQL paths are maintained in parallel.
- Publish validation is performed in the owner-owned `ProductCatalogSchemaService`: required effective attributes must be filled before the product transitions to `Active`. Product document updates validate the persisted candidate category and translations inside their transaction whenever the resulting status is `Active`; typed product-value patches validate active-product completeness after applying all patches and before committing. Localized text-like values require an explicit non-empty translation row; whitespace-only text (including Unicode whitespace) does not satisfy publication or required-locale checks. Decimal Product/Variant EAV writes share the exact NUMERIC(20,6) range and scale check with SKU weight, allowing negative attribute values where declared rules permit them. Text EAV writes reject NUL even without custom validation rules. Option attributes require saved option relations, and create-with-publish is rejected for categories with required typed attributes.
- Product document and typed-value writes acquire the shared tenant-scoped schema advisory fence before reading the effective form, definitions, and options. Schema-policy writers acquire the exclusive side of that fence and validate effective variant-axis policy impacts before committing. This serializes Product writes with Product-owned schema administration.
- Native Product category reads use the strict Taxonomy owner projection on both pool and transaction connections: missing hierarchy placements and invalid parent scope fail closed rather than becoming synthetic roots. A missing provider returns dependency-unavailable for nonempty or unrestricted category reads; an explicit empty selection remains a no-op.
- In the co-located native composition, Product writes and Taxonomy hierarchy writers share the same tenant-scoped serialization point on PostgreSQL; SQLite also reserves its single writer before hierarchy reads. Product effective-form inheritance, inherited group-label ancestry, and storefront/admin category subtree filters and facets now consume strict Taxonomy owner snapshots on all supported database engines; they no longer infer parents from Product's `path` projection or the legacy `parent_id` compatibility column. Missing owners, invalid scope/canonical identity, incomplete parent chains and cycles fail closed. Product `path` remains a navigation projection and still needs a reparenting refresh protocol; that remaining projection issue does not affect schema inheritance or category filtering.
- Repeated owner publish/unpublish/archive commands targeting the current status are no-ops: they preserve editorial revision, timestamps, and lifecycle events. These state-level no-ops are not durable replay: lifecycle caller keys are currently validated but not persisted as receipts (see [write boundary](./write-boundary.md)).
- Effective form loads localized options in a single bounded query by effective attribute ids. Group-label resolution follows the same root-to-leaf Taxonomy ancestry as schema inheritance: the nearest category-local label wins, and the nearest applicable schema label fills any remaining `group_code`; labels use the host locale. The product admin groups fields by label/code, displays typed controls and sends only dirty patches after saving the product and its primary category.
- The former Product-to-Index projection has been removed with Index v1. Product and Search must not depend on an Index projection until the generic Index Engine publishes replacement owner contracts.
- Search consumes Product's public transport contract for category and attribute options. The Product write model remains authoritative for schema inheritance and detached-value handling.
- Visibility flags are computed with priority `global attribute defaults < schema/category overrides < channel settings`. Overrides are tri-state: a missing field inherits the previous value, explicit `false` disables the behavior. The resolver preserves overrides through live inheritance and clone snapshots.
- Choose the virtual kind in either admin and enter the V1 rule as JSON. The native and
  GraphQL create adapters pass the rule text to the same Product decoder so that integer
  price bounds retain their precision. Product validates both predicates and references when
  creating the category.
- Virtual category uses a bounded V1 rule contract. All filled predicates are combined with AND: `statuses`, `primary_category_subtree_id`, overlapping range `price_min`/`price_max`, `in_stock` and a list of `attributes` with `eq`/`range` operators. Attribute rules work only with stable option codes and locale-neutral product values; localized and variant-only attributes are rejected on the write-side. Equality predicates must use the catalog's typed scalar value syntax; attribute and option codes must match the stored identities exactly. Unknown or operator-incompatible rule fields are rejected without changing the flat V1 wire format. Catalog title searches, attribute filter values and virtual category equality values reject embedded NUL before storage access. Regression tests are authored, not executed.

```json
{
  "version": 1,
  "statuses": ["active"],
  "primary_category_subtree_id": "00000000-0000-0000-0000-000000000000",
  "price_min": 1000,
  "price_max": 5000,
  "in_stock": true,
  "attributes": [
    { "code": "brand", "operator": "eq", "value": "rustok" },
    { "code": "weight", "operator": "range", "min": "1.0", "max": "2.5" }
  ]
}
```

Product validates and stores rules at category creation. The storefront category filter resolves the structural subtree. Evaluation of saved virtual rules for storefront results remains open.

## Integration

- the module is part of the ecommerce family and must maintain its own storage/runtime boundary without returning responsibility to the umbrella `rustok-commerce`;
- product-owned admin/storefront UI, native server functions, GraphQL contract types and FBA read port are published by the owner `rustok-product`; `rustok-commerce` only composes the ecommerce family and does not reclaim product service/DTO ownership;
- cross-module contract changes must be synchronized with `rustok-commerce` and neighboring split modules.

## Search document inputs

Product owns the exact-locale document facts that will feed its Search source.
`project_search_document_facts_in` currently reads Product, Variant,
Taxonomy, Pricing and Inventory facts in the caller-owned PostgreSQL snapshot.
Its `category_ids` contain direct canonical memberships plus active,
live structural/collection ancestors resolved through the transaction-bound
Product Taxonomy port. Inactive, deleted and virtual ancestors are not indexed;
virtual-rule evaluation remains unsupported. Its per-SKU availability mirrors
the storefront admission rule: positive public-channel stock or the Product-owned
`continue` backorder policy. Search facts distinguish missing stock proof,
positive stock, backorder permission and orderability without persisting raw
inventory counts. Channel-selected base prices remain base prices, not
customer/region/quantity-tier quotes.

Product registers `ProductSearchProjectionSourceFactory` in runtime extensions;
Search materializes the source from the embedded Product catalog runtime and
writes its localized documents through `SearchProjectionDriver`. Product and
Variant events re-read current owner facts, Product deletion is a refetch, and
CatalogCategory create/update/delete events rebuild the Product scope. The
Product channel repair worker also uses the registered source and driver.
Search no longer contains a direct Commerce SQL writer. The query engine now reads owner-projected facets for category and attribute
filters, attribute facets and sort keys. This source-only rewrite still needs
clean-schema PostgreSQL verification and existing-document repair before the
serving cutover can be considered complete. The host's Search audience registry remains
an independent serving gate.

## Search metadata

- The Leptos product admin package exports `fetch_catalog_search_options` and neutral option DTOs. The helper requires the host effective locale, uses a current-tenant native `#[server]` endpoint with a parallel GraphQL selected path and is already connected in `apps/admin` through host-owned `SearchAdminComposition` without a direct dependency from search UI on `rustok-product`.
- The Leptos product storefront package publishes a separate `fetch_catalog_search_options`. The native server function and `storefrontCatalogSearchOptions(locale: String!)` use the Product schema read port and the same Product-owned option projection. It returns structural category IDs and filterable attribute codes scoped to Product or Both, with labels for the requested locale. `apps/storefront` supplies its effective locale through `SearchStorefrontComposition`.
- The Next storefront has a mirror product-owned helper `apps/next-frontend/packages/rustok-product::fetchCatalogSearchOptions` which reads the same public GraphQL contract and returns safe DTOs to the host search composition without a direct product dependency inside the search package.

- The Next admin product package reads structural category IDs from `catalogCategories` and filterable Product or Both attribute codes from `productAttributes`. The helpers request labels with the host effective locale. The host passes the resulting options to Search.

## SEO ownership

- `rustok-product/admin` already keeps an owner-side product SEO panel via
  `rustok-seo-panel`, without moving product metadata editing into `rustok-seo-admin`.

## Storage ownership and ER summary

`rustok-product` owns the catalog rows, product translations, variants, axes, attribute options,
catalog categories, EAV schema/value tables, and `product_tags`. `rustok-taxonomy`
owns term identity; `rustok-inventory` owns stock quantities; `rustok-pricing`
owns resolved prices; `rustok-media` owns media assets; and shipping-profile
identity belongs to the commerce shipping capability. `products.primary_category_id`
is the only canonical primary-category source.

`product_images.media_id` stores a Media-owned asset UUID without a direct
foreign key to Media storage and is non-null in the Product target schema.
The accepted retention cutover replaces the read-only decorator with a Product-owned
consumer port composed inside receipt admission. New images retain an exact Media hold
before the Product transaction; image/Product removal atomically queues postcommit release.
Missing provider and incomplete legacy provisioning fail closed. Bounded operator audit,
backfill and queue status preserve owner boundaries. See the
[workflow, maintenance-window cutover and unexecuted gates](./media-reference-retention.md)
and the [accepted ADR](../../../../DECISIONS/2026-10-17-product-image-media-reference-retention.md).
Source implementation is not Rust/database/live transport certification.

The target-schema migration removes unused compatibility fields from product,
translation, option, image, and variant storage and aligns
`product_variants.weight` with the owner ORM's `NUMERIC(20,6)` type. Product create, SKU create and SKU update
reject negative, out-of-range or inexact weights before storage; trailing
fractional zeroes do not count against the six-digit scale. Catalog creation,
translation and nullable text patches, price channel slugs, shipping-profile
admission and image alt text reject embedded NUL rather than passing it to
PostgreSQL or owner collaborators. Source regressions have not been executed.
Inventory
management and quantity fields remain while current owner-port consumers use
them. The globally visible storefront page path is backed by a partial
tenant/status/published ordering index whose live plans are checked at 10k,
100k, and 1M rows.

### Storefront publication days

Product owns the exact count and page in one read snapshot. The unfiltered
publication-date sort reads `product_publication_days`, a derived summary
of active, published products by tenant, UTC day or hour and channel.
The key includes `span_seconds` (86400 or 3600). Both use the Unix start
of the interval in `day_start`. Never sum across both granularities. A globally
visible product contributes to the empty channel exactly once. Restricted
products contribute once per allowed channel, and malformed visibility
contributes nothing. A named channel combines its own entries with global
entries. The page query still applies all original visibility checks.
Both parts of a split page select only the product ID, status, seller, vendor,
product type and creation and publication timestamps. SQL evaluates metadata
predicates without sending the full JSON document to the card mapper.
The same query picks the first image ID by position and then ID. If no
product has an image, no media batch query runs. Otherwise the service
reads the selected images and their localized alt text in the same snapshot.

For the storefront page, one parameterized UNION ALL reads translations
(locale, title and handle) and ordered tag attachments for the same tenant
and page IDs. Each translation and attachment appears once regardless of
the other relation's size. The public locale selector still prefers the
requested locale and then the site default. Taxonomy resolves term names
after the Product snapshot commits.

The first page reads only the exact sum of the daily counts. The ordered
product index already starts at the required edge in either direction.
Later pages use one running sum whose maximum is the exact total. Only named channels need to combine counters
sharing a boundary. The cumulative count locates the requested day. The query seeks to its
boundary and skips only the local prefix. When both edges of a page
are more than 1,024 visible products from the day boundaries, a second
lookup uses just that day's hourly counts in the same snapshot. Their
sum must match the daily count. A discrepancy aborts the read. The seek
and split rules below then apply at the hour boundary. If a page fits in one day it
can start at the other edge and restore the result order. When a page crosses
midnight and its local offset exceeds a page, read the first day's tail
in reverse and the remainder forward from the same UTC boundary in the
same snapshot. This trades one extra query for avoiding a deep local skip.
Short offsets keep a single open range. Equal timestamps
use the original creation time and ID tie-breakers. Empty pages avoid a
second traversal. Many products published in the same hour can still
require a large local offset. Sparse channel visibility can require
scanning additional candidates. Search, category, tag, brand, attribute,
axis and price filters and creation-time sorting retain their existing
exact filtered counts and nearer-end traversal.

Apply `m20261228_000056_create_product_publication_days` before deploying
the new reader. The PostgreSQL migration blocks Product writes while it
builds the ordered index and backfills counts. Schedule a maintenance
window and allow disk for the index, temporary data and WAL. Statement
triggers apply net deltas in key order in the writer transaction and
clear the summary on truncate. Bulk updates have transition-table costs
and concurrent writers can contend on a popular publication day. Each
visible contribution updates both granularities. Moving within one day
can change the hourly counters without affecting the daily total. Do not
bypass triggers on imports. To rebuild, stop readers and writers and
reapply the migration through the owner migration runner after rollback.
Revert application readers before removing the schema. SQLite scale tests
use a frozen fixture with precomputed days and hours. They provide no PostgreSQL
trigger, concurrency or migration timing evidence.

See the [SQLite measurements](../../../../docs/architecture/performance-baseline.md#product-catalog-on-sqlite)
and [reproduction steps](../../../../ops/benches/README.md#in-process-sqlite-catalog-check).

For a separate single-store SQL scaling run, configure
`RUSTOK_MIGRATION_SMOKE_ADMIN_URL` on a dedicated PostgreSQL instance with
capacity for 100 million rows, all indexes and WAL. The fixture creates
and drops a temporary database. Run only the selected test.

```sh
RUSTOK_PRODUCT_PLAN_SCALE=100m cargo test --locked -p rustok-product --test postgres_migrations storefront_queries_use_indexes_at_representative_scales -- --ignored --exact --nocapture
```

This opt-in profile inserts batches of 100,000 globally visible active
products for one tenant and prints page and exact-count plans at 1M,
10M and 100M. The page must use a publication index. The count can
legitimately scan the entire relation. These are SQL measurements for
product rows only. The [HTTP benchmark](../../../../ops/benches/README.md)
exercises the deployed storefront and cache separately.

```mermaid
erDiagram
    products ||--o{ product_translations : localized_as
    products ||--o{ product_variants : has
    products ||--o{ product_categories : navigates
    catalog_categories ||--o{ product_categories : classifies
    products }o--o| catalog_categories : primary_category
    products ||--o{ product_attribute_values : has
    product_attributes ||--o{ product_attribute_values : defines
    product_attributes ||--o{ product_attribute_options : offers
    product_attribute_values ||--o{ product_attribute_value_options : selects
    product_attribute_options ||--o{ product_attribute_value_options : chosen_by
    products ||--o{ product_variant_axes : configures
    product_attributes ||--o{ product_variant_axes : serves_as
    product_variant_axes ||--|{ product_variant_axis_values : allows
    product_attribute_options ||--o{ product_variant_axis_values : permitted_by
    product_variants ||--o{ product_variant_attribute_values : has
    product_attributes ||--o{ product_variant_attribute_values : defines
    product_variant_attribute_values ||--o{ product_variant_attribute_value_options : selects
    product_attribute_options ||--o{ product_variant_attribute_value_options : chosen_by
    products ||--o{ product_tags : tagged_with
    taxonomy_terms ||--o{ product_tags : attached_by
```

All product tenant-bearing references use `(tenant_id, id)` composite foreign
keys where the referenced table can be independently tenant-scoped. Product
handle and SKU identities are tenant-scoped; root-category slugs are tenant-
scoped through a partial unique index. Product status, primary-category, EAV,
and tag constraints are specified in product-owned migrations.

GraphQL and native admin/storefront boundaries share
`map_product_public_error`. Internal error detail is logged with operation,
boundary, stable code, and correlation id; clients receive only the safe public
descriptor.

## Fulfillment capability boundary

The Product read contract already exposes the typed `ProductFulfillmentRequirement` (`digital` or `physical`) derived from `product_type`, including the legacy `virtual` alias. The Product write owner rejects new digital products and physical-to-digital transitions while no Digital Fulfillment owner exists; it also rejects new shipping-profile assignments to digital Products and Variants. Existing digital records remain readable and editable as catalog records.

Product validates physical shipping-profile slugs against the active Shipping Profile owner and returns the selected slug, but it does not yet publish an immutable profile-compatibility snapshot or own digital file/download delivery. The remaining cross-owner work is the Digital Fulfillment owner and an authoritative profile compatibility contract consumed by Cart and Order. This boundary is governed by [`docs/architecture/settings.md`](../../../../docs/architecture/settings.md).
## Verification

The attached-localized-value migration and Media reference protocol suites
cover both SQLite and explicitly disposable PostgreSQL. Their PostgreSQL
fixtures now use `with_postgres_database` with exclusive creation, supervised
pool close and error/panic/cancellation cleanup; no pre-drop or localhost
fallback. The two variant-axis/attribute-definition server scenarios likewise
register their independent transaction pools and retain synchronized barriers,
deadlines and existing owner assertions.

The [scoped Product fixture workflow](../../../../.github/workflows/product-owned-fixture-contract.yml) verifies the two module targets in both
database profiles (five default tests and two explicitly enabled PostgreSQL
tests). It does not build the server. To run the two heavy axis/definition
contracts separately, set the explicit disposable
`RUSTOK_MIGRATION_SMOKE_ADMIN_URL` and use:

```sh
cargo test --locked -p rustok-product --test attached_localized_migration --test media_reference_protocol
cargo test --locked -p rustok-product --test attached_localized_migration --test media_reference_protocol -- --ignored --test-threads=1
cargo test --locked -p rustok-server --test product_variant_axis_policy_postgres -- --ignored --test-threads=1
```

Same-revision runtime evidence for these migrated fixtures remains pending.

- `npm.cmd run verify:product:runtime-fallback-smoke`
- `npm.cmd run test:verify:product:runtime-fallback-smoke`
- `npm.cmd run verify:ecommerce:fba`
- `npm.cmd run test:verify:ecommerce:fba`
- cargo xtask module validate product
- cargo xtask module test product
- ignored owner-local PostgreSQL schema, latest-step rollback and reapply, and
  10k/100k/1M query-plan tests in `tests/postgres_migrations.rs`. The isolated
  fixture installs the Taxonomy owner schema. The category cutover and other
  irreversible steps bound the supported rollback range.
- targeted commerce tests for the product domain when changing runtime wiring

Cargo checks remain a targeted/live evidence step before promoting product FBA to `transport_verified`; the current fast gate for boundary evidence does not require Rust compilation.
## Related documents

- [README crate](../README.md)
- [README admin UI](../admin/README.md)
- [`rustok-product` implementation plan](./implementation-plan.md)
- [Product write boundary](write-boundary.md)
- [Attribute/option definition lifecycle](write-boundary.md#attribute-and-option-definition-lifecycle) — selected-owner receipt command, stable UUIDs, bounded refusals and Next/Leptos exact-request recovery; regression sources and runtime gates are unexecuted.
- [Axis preview, atomic application and standalone SKU recovery](variant-axis-reconfiguration.md) — source implementation of Next/Leptos immutable full-request recovery with explicit unexecuted release gates.
- [Bounded sparse combination browsing and explicit tuple picking](variant-combinations.md) — local projections over canonical configuration/membership; no new writer, price or stock generation, with unexecuted release gates.
- [Product unpublish and archive lifecycle events](product-unpublish-archive-events.md)
- [Media reference retention](media-reference-retention.md)
- [Product lifecycle collaboration](product-lifecycle-collaboration.md)
- [Product public error diagnostic safety](product-public-error-diagnostic-safety.md)
- [Category locale contract](category-locale-contract.md)
- [Category taxonomy binding](category-taxonomy-binding.md)
- [Variant nullable patches](variant-nullable-patches.md)
- [Reference hardening current](reference-hardening-current.md)
- [Admin catalog search options error safety](admin-catalog-search-options-error-safety.md)
- [Admin category GraphQL read error safety](admin-category-graphql-read-error-safety.md)
- [Admin fallback GraphQL mutation error safety](admin-fallback-graphql-mutation-error-safety.md)
- [Admin primary GraphQL mutation error safety](admin-primary-graphql-mutation-error-safety.md)
- [Admin primary GraphQL read error safety](admin-primary-graphql-read-error-safety.md)
- [Storefront GraphQL error safety](storefront-graphql-error-safety.md)
- [Index graph projection ledger](index-graph-projection-ledger.md)
- [Index locale refresh ledger](index-locale-refresh-ledger.md)
- [Index refresh canonical writer](index-refresh-canonical-writer.md)
- [Index refresh event family](index-refresh-event-family.md)
- [Index refresh relay step](index-refresh-relay-step.md)
- [Index sales channel relation convergence](index-sales-channel-relation-convergence.md)
- [Index sales channel relation freshness](index-sales-channel-relation-freshness.md)
- [Index sales channel relation ledger](index-sales-channel-relation-ledger.md)
- [Index variant refresh ledger](index-variant-refresh-ledger.md)
- [Commerce split plan](../../rustok-commerce/docs/implementation-plan.md)

## Value-write serialization and lifecycle-only editing

Product value patch/clear and Variant value patch/clear acquire their owner locks before resolving
category-dependent state on the same transaction. Variant writes lock the parent Product before
the Variant, matching catalog update/delete/axis commands; the observed parent is rechecked under
the Variant lock. This protects against Product category changes, not independent concurrent
schema administration. SQLite test paths omit unsupported `FOR UPDATE` after acquiring the
parent write lock; PostgreSQL keeps the row locks. Exact-locale EAV Translation apply
also takes parent owner locks before the value row lock and verifies its owner predicates before
reading the CAS snapshot, avoiding the inverse value-to-owner order.

Next status changes use a separate lifecycle callback that sends only Product identity, status,
and the predecessor revision through the existing update API. They never submit unsaved document
fields or turn omitted nullable fields into clears. The status badge and local revision change
only after owner success. Same-status lifecycle-only updates preserve revision/timestamps, but a
supplied stale revision is still refused before that no-op.

## Product workflow remediation (2026-10-17)

The Next create adapter now preserves supplied translations (including SEO), primary category,
shipping profile, barcode, compare-at price, and inventory policy. An explicit zero price is not
silently dropped. The editor fences obsolete category-form responses and reloads by category and
locale. See the [implementation plan](./implementation-plan.md#workflow-remediation-2026-10-17)
for verification and remaining work. These changes do **not** make the multi-request editor save
atomic. That historical Media status is superseded by the 2026-10-18 accepted/source-implemented workflow; runtime verification remains open.

The follow-up also cuts Next money paths over to major-unit decimal strings and narrows catalog
price reads/replacement to unscoped base rows, preserving stored Pricing contexts. See
[base-price write semantics](./write-boundary.md#catalog-base-price-replacement) and the
[verification limits](./implementation-plan.md#decimal-money-and-catalog-base-price-scope-follow-up).
Next Product detail overlays Pricing by Variant ID only and has no missing-Pricing catalog fallback.
Rust execution, mounted UI/context coverage and atomic/durable aggregate save remain open.

All fourteen catalog commands now build their public response on the write connection before
commit and bind external command-port calls to durable owner receipts. Source wiring and mutation
guards pass; Rust/database execution is still outstanding. See the
[receipt write boundary](./write-boundary.md#lifecycle-receipts-and-pre-commit-results). This is not
atomic document/EAV save, client retry certification, or Media retention approval.

### Atomic editorial values

Catalog create/update compose locale-scoped typed values inside the document transaction before
Active publication validation. Next and the mounted Leptos editor send those values in the same
command; independent schema/value commands remain separately receipted. See the
[atomic editorial follow-up](./implementation-plan.md#atomic-editorial-follow-up-2026-10-17)
for source evidence and the still-open runtime, whole-screen Variant and browser-retry work.


## Nullable Variant patches (2026-10-18)

The [nullable Variant update contract](./variant-nullable-patches.md) supersedes earlier notes
that Variant nullable updates still conflate missing and null. Product now owns Keep/Clear/Set
for all five nullable fields, with Set-only Shipping admission, GraphQL exact-decimal mapping,
Next command-shaped callback/action forwarding, separate Leptos create/update drafts and
complete-draft retry intent. The unused foundation update DTO is removed. Source verification
and WASM formatting are not compilation or runtime proof. Ten new Rust regression scenario
sources are unrun, existing editor validation sources are migrated, and no test suite was run.
Mounted transports, database/concurrency/rollback and actual UI gates remain open; this does not
close durable child-command retry or whole-screen Variant atomicity gaps or advance readiness.


## Flex/error/receipt boundary (2026-10-18)

Flex conversion is exhaustive and payload-safe; fixed Product entity registration rejection is
internal rather than client validation. Storage class is preserved. Catalog command and receipt
replay-decode diagnostics no longer render raw owner/serde errors. The shared catalog/schema/
Translation failure finalizer persists only non-retryable Validation/NotFound/Conflict; an invariant
or permission failure is not terminal merely because `retryable=false`. See the
[current diagnostic contract and open runtime gates](./product-public-error-diagnostic-safety.md#flex-and-receipt-failure-continuation-2026-10-18).
Six new Rust scenario sources are unrun; no test suite was executed. Broader Core/Taxonomy
classification, mounted runtime and lease-reclaim execution remain open. Readiness is unchanged.


## Taxonomy and Core error continuation (2026-10-18)

The [current error boundary](./product-public-error-diagnostic-safety.md#taxonomy-and-nested-core-continuation-2026-10-18)
now distinguishes Taxonomy write refusals from read-projection corruption and centrally classifies
nested Core failures across Product read/write/Translation and shared public/HTTP adapters.
Generic conflicts have an owner Conflict variant rather than Validation text. GraphQL definitive
outcomes require a known domain code and actual domain kind; the shared receipt allowlist and
existing stored receipts remain unchanged. The three category source guards now track current
same-ID/all-backend owner composition rather than retired donor/binding/closure compatibility.
Seven new Rust scenarios and strengthened existing hierarchy scenarios are unrun. Sixteen standalone
source guards and WASM formatting/idempotence of 27 Rust files pass; these do not prove compilation,
mounted behavior, rollback/replay/reclaim or privacy at runtime. No test suites or CI were run.


## Native storefront context admission (2026-10-18)

Catalog list, facets, detail/Pricing and search options now require the canonical trusted
`RequestContext` before owner reads. Extractor rejection is no longer treated as an absent
optional context; valid anonymous/no-channel contexts remain allowed. Raw rejection/channel/
locale/correlation payload is removed from affected context diagnostics. See the
[current contract](./product-public-error-diagnostic-safety.md#native-storefront-context-admission-continuation-2026-10-18).
This is source-only, unintegrated work: five new negative guard scenarios are unrun;
compilation, host middleware composition and mounted behavior remain maintainer gates.


## Admin catalog trusted context (2026-10-18)

Native list and facet reads now propagate canonical RequestContext rejection before owner
queries, even with an explicit locale. Existing authentication, permission and tenant checks
remain mandatory. Successful locale precedence and owner translation fallback are unchanged.
See the [current contract](./product-public-error-diagnostic-safety.md#admin-catalog-context-admission-continuation-2026-10-18).
This is source-only/unintegrated: two new source scenarios are unrun; compilation, host trusted
resolved-locale composition, and mounted profile behavior remain maintainer verification gates.


## Schema/tag read diagnostic continuation (2026-10-18)

Both owner read adapters now reuse bounded Product context/error fact projections instead
of logging raw errors, admission message/code text or identity values. Existing classification,
public envelopes and read admission are preserved. See the [current contract](./product-public-error-diagnostic-safety.md#schema-and-tag-read-diagnostics-continuation-2026-10-18).
Eight scoped source guards and four-file formatting/idempotence pass; three new Rust scenarios
are unrun. Compilation, log capture, runtime and broader Product diagnostics remain open.


## Storefront attribute warning safety (2026-10-18)

Unsupported-type/missing-scalar projection warnings now retain bounded shape only, without
stored identity/code/type/error payload. Existing best-effort omission and valid false/zero/
localized formatting semantics are preserved. See the [current contract](./product-public-error-diagnostic-safety.md#storefront-attribute-degradation-diagnostics-continuation-2026-10-18).
Six scoped source guards and one-file formatting/idempotence pass; four new Rust scenarios
are unrun. Compilation, captured tracing and mounted projection execution remain open.


## Storefront HTTP read warning safety (2026-10-18)

The compatibility read port now logs bounded context/error shape and pagination failure flags,
not caller identity strings or exact rejected page inputs. Existing HTTP classification,
visibility and pagination behavior are preserved. See the [current contract](./product-public-error-diagnostic-safety.md#storefront-http-read-diagnostics-continuation-2026-10-18).
Six scoped source guards and one-file formatting/idempotence pass; two added Rust scenarios
are unrun. Compilation, captured tracing and mounted HTTP execution remain open.


## Catalog command diagnostic safety (2026-10-19)

Seven Product command-boundary events now use canonical context/error facts instead
of caller correlation/tenant strings, Product UUIDs and raw receipt/admission codes.
Public mapping, write admission, request fingerprints and receipt replay/finalization
are preserved. See the [current contract](./product-public-error-diagnostic-safety.md#catalog-command-diagnostics-continuation-2026-10-19).
Six scoped source guards and Rust formatting/idempotence pass; two new Rust scenarios
are deliberately unrun. Compilation, tracing capture and transaction/runtime gates remain open.


The Flex schema projection fixture now uses one exclusive group for its
source and Product databases. Both direct Product service generations,
optional Taxonomy service and mounted host are registered before readiness;
the embedded Flex gRPC task aborts on drop. Mounted host output has a
per-stream cap. If a host invokes a browser/probe, successful exit plus
mounted output/trace evidence must explicitly confirm descendant completion;
timeout, failure or cancellation retains both databases for operator recovery
rather than pretending unknown grandchildren have been reaped. The existing
Product Flex workflow runs the isolated PostgreSQL/service case; optional
mounted host/browser evidence remains manual.
