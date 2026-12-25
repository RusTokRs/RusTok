# rustok-product

> Canonical large-module reference hardening is in progress.
> See [docs/reference-hardening-current.md](docs/reference-hardening-current.md) for the current
> Blog-v1 parity cursor. Existing Product capability/evidence documents remain authoritative for
> their own runtime and feature scopes.
> See [CRATE_API.md](CRATE_API.md) for the verified public crate API specification and platform capability bindings.

## Purpose

`rustok-product` is the default catalog submodule of the `Ecommerce` family.

## Attributes, options and variants

An **axis** is the role an attribute plays when its value distinguishes variants
of a particular product. A shirt and a jacket can share the same Color dictionary
and allow different colors. The shirt below comes in Red/M and Blue/L.

| Term | Question it answers | Shirt example |
| --- | --- | --- |
| Attribute | Which property does the catalog define and what is its type? | Color, a single choice (`select`) |
| Attribute option | Which named value belongs to that dictionary? | Red |
| Attribute schema | Which properties and rules apply through the primary category? | Clothing requires Size as an axis and allows Color |
| Product attribute value | What describes the product as a whole? | Material = Cotton |
| Variant axis | Which attribute distinguishes this product's variants? | Color is one axis, Size is the other |
| Allowed axis value | Which dictionary option may this product use? | Red or Blue for Color, M or L for Size |
| Variant | Which concrete item can the buyer select? | The red shirt in M, identified by its variant UUID |
| SKU | What optional business code identifies that variant for the merchant? | `SHIRT-RED-M` |
| Variant attribute value | What is true of this particular variant? | Color = Red and Size = M define the combination. Fabric density = 220 g/m² describes it. |

`product_variant_axes` links products and attributes many-to-many.
`product_variant_axis_values` limits each link to the allowed dictionary options.
The actual choices live in the variant's ordinary attribute values. Each variant
selects exactly one allowed option per axis. The database derives the unique
combination within the product from those choices. Changing a label or the axis
order preserves the variant UUID used by Cart, Pricing and Inventory.

Allowing two colors and two sizes does not create four variants. Here Red/L
does not exist, while Red/M can exist and be out of stock. A product without
axes has exactly one default variant. See the [storage relationships](docs/README.md#storage-ownership-and-er-summary)
and [variant axis decision](../../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md).

## Standalone catalog profile

Product follows the [canonical FBA layout](../../../docs/backend/module-backend-implementation.md#remote-fba-module-layout):

- `rustok-product-ports`: published owner ports, DTOs, domain models, and optional `grpc-client`/`grpc-server` tonic adapters in `ports/`.
- `rustok-product`: canonical domain implementation, SeaORM entities, migrations, and standalone service binary in `src/bin/service.rs` (under feature `service`).
- The standalone daemon binary is named `rustok-product-catalog-service` and executed via `cargo run -p rustok-product --bin rustok-product-catalog-service --features service`.
- The modular monolith remains the default deployment mode.

The remote capability remains bounded to its supported operations.
Product consumes Flex definitions through `flex-ports` and validates attached values
with the shared `rustok-core::field_schema` routines. Product publishes owner
events through Events and retains command receipts in its own transaction.
The standalone daemon composes one Events writer for commands and Product Index
refresh publication from the database's delivery state. An admitted Iggy journal
uses the same PostgreSQL WAL handoff as the main host. With no journal checkpoint,
the daemon uses Outbox and its relay. An initialized checkpoint awaiting broker
admission keeps publishing daemons paused. A read-only catalog daemon needs
neither transport. The deployment still owns the relay or WAL publisher, broker,
and consumers.
The current separate-process profile uses the platform-migrated schema. A Product-only
database still requires separating the historical Tenant and Taxonomy migration
boundaries and providing the remaining owner capabilities.

For bounded storefront cards and filtered catalog pages, optionally configure
`RUSTOK_PRODUCT_PRICING_GRPC_ENDPOINT` and the dedicated
`RUSTOK_PRICING_STOREFRONT_GRPC_BEARER_TOKEN`. Use HTTPS, with optional
`RUSTOK_PRODUCT_PRICING_GRPC_CA_CERT_PATH`; test-only IP loopback plaintext
requires `RUSTOK_PRODUCT_PRICING_GRPC_ALLOW_INSECURE_LOOPBACK=true`.
A selected Pricing provider is authoritative: Product sends the verified public
channel and the selected Product IDs after committing its read snapshot. An
unavailable remote provider does not become an unpriced response or trigger an
embedded fallback. This read-only binding does not configure price writes,
Product detail pricing, or legacy list pricing. See
[Pricing service configuration](../rustok-pricing/README.md#standalone-storefront-price-reads).

## Known Limitations / Pending Implementation

Catalog attribute filters and facets currently read product-level values.
The web buyer can select a variant by its axes, but those choices do not
automatically populate catalog filters. Use `scope = variant` for an
axis-only value such as the Color on each SKU. Publication uses the actual
SKU selections and does not require copying one to the Product. With
`scope = both`, Product and Variant values are independent; ordinary
requiredness checks both levels. Use that scope only when there is a
separate fact at each level. `variant_axis_policy = required` checks that
the draft has a configured axis; `default_variant_axis` is only an editor hint.
Both the explicit Publish command and a status update to Active revalidate
the draft’s axes against the current category before activating it.
The [variant axis delivery plan](docs/implementation-plan.md#variant-axis-delivery)
covers these gaps, editor and mobile workflows, and decisions on local
options, capacity and numeric values.

Product registers its Search projection source factory and constructs
owner documents from the embedded catalog runtime. Unavailable runtime input
is an explicit error, not an empty catalog. Documents include category and
normalized attribute facts in their facets as well as the existing payload.
Search now writes Product documents only through the registered Product owner
source and `SearchProjectionDriver`; the direct Commerce SQL writer and its
fallback have been removed. Product/Variant invalidation, Product deletion
refetch, taxonomy CatalogCategory lifecycle rebuilds and driver-locked entity deletion
are source-wired. Existing Product documents still require bounded owner rebuild
and PostgreSQL verification. The query engine is now source-wired to owner facets for category filters,
attribute filters, facets and sort keys. This remains uncompiled and unverified
on clean PostgreSQL; existing Product documents require repair and channel/locale
parity remains open. The owner input derives per-SKU
channel availability from Inventory's channel-scoped stock evidence and
Product's backorder policy, preserving missing stock proof without exporting
raw counts. It also carries channel-selected base prices, not personalized or
tiered quotes. Product publication and channel visibility facts do not replace
Search's separate declared-corpus serving admission; channel withdrawal without
a Product event and complete locale/channel refresh coverage remain open.

Both mounted category workspaces still lack complete category update/reparent/delete
and direct localized SEO authoring. The selected Product schema ports and Commerce
GraphQL now expose category move, exact copy and SEO updates, advisory delete
preflight and guarded hard delete in source; PostgreSQL and the selected Flex/Taxonomy
cleanup capability remain necessary for hard deletion. Native/client exposure,
public redirect policy and runtime verification remain open.
Taxonomy hierarchy primitives are not a substitute for Product's inherited-form,
SKU and membership admission. Missing Taxonomy provider writes now return retryable
unavailability rather than terminal validation. Follow the existing
[category CRUD review](docs/implementation-plan.md#category-crud-boundary-continuation-2026-12-15-source-only).

Category creation persists localized Product SEO title/description only on PostgreSQL.
Blank optional SEO fields are treated as absent. A create with nonblank SEO on an
unsupported storage backend is rejected before Taxonomy or Product writes rather than
silently losing the submitted copy. Direct editing/clearing of existing category SEO
and category reparenting/deletion still need mounted client parity; see the
[functional review matrix](docs/implementation-plan.md#catalog-functional-review-2026-12-15).

The host defaults to embedded Product for both reads and commands. Set
`RUSTOK_PRODUCT_DEPLOYMENT=grpc` to select both remote providers, or use
`RUSTOK_PRODUCT_CATALOG_PROVIDER` and `RUSTOK_PRODUCT_COMMAND_PROVIDER` to override
either capability. The original read selector alone keeps commands embedded. Both remote
providers use the same service endpoint and separate credentials. See the
[deployment configuration](ports/README.md).

For category filters on the standalone Product filtered list, configure the
existing Taxonomy gRPC endpoint and also set
`RUSTOK_TAXONOMY_PRODUCT_CATEGORY_PARENTS_GRPC_BEARER_TOKEN` to the dedicated
credential configured on Taxonomy. Product retains lifecycle policy and selects
live structural descendants from the strict Taxonomy parent projection; an
unavailable hierarchy does not become an unfiltered page. This only wires the
standalone Product list: remote facet/category projection in Index and serving
admission are separate.


| Surface | Current selected remote profile |
|---|---|
| Product projection, variant-to-product projection, basic published list | Implemented by the three gRPC RPCs. |
| Storefront SKU projection for Cart | A separate gRPC operation delegates lifecycle, channel and locale handling to Product. |
| Storefront lists and detail | gRPC serves filtered lists, facets, detail by Product ID or handle, and the existing REST and GraphQL list projections. Tagged list results require Taxonomy term names. The standalone owner returns a retryable unavailable error when it needs Taxonomy. |
| SKU identity lookup and enumeration | Both Product identity-port operations use the same remote Product owner. |
| Index replay and serving | Product and ProductVariant replay support gRPC to the owner. Channel convergence can run with separate databases. Absence watermarks and query admission still require the shared PostgreSQL profile. |
| Flex attached values | Locale-aware gRPC reads use a dedicated credential. Embedded update/delete require transaction-bound Modules policy; the standalone daemon rejects writes until that authority is wired. |
| Flex schema reads | The host injects the embedded Flex schema-read port for Product and variant catalog projections. The standalone service can instead use a local, versioned projection of Flex definitions for catalog reads, commands and attached values. |
| Storefront filter resolution and schema reads | The authenticated, typed attribute filter RPC uses the same Product vocabulary and locale rules as the catalog. It does not expose administrative schema reads. Category-filtered lists and facets use the selected Taxonomy ancestry port; when the remote port is selected, an outage fails the category-filtered request without an embedded fallback. Category-less facets do not call ancestry. The combined-filter Index comparison is an isolated regression, not serving admission. |
| Native admin list/facets and schema operations | Some paths still construct embedded owner services. |
| Product commands | Fifteen RPCs delegate to the same owner service when explicitly enabled. Separate-process write parity and recovery are still open. |
| Product/Pricing/Inventory transactions and external capabilities | Inventory still requires local Product identity in shared transactions. The standalone owner lacks the embedded Pricing, Shipping Profile and Media bindings. |

Product create and metadata update capture the Flex schema once on the write
connection and reuse it for the committed response. The receipt stores that
response for retries. Later catalog reads resolve fields against the current
schema.

The July 29 maintainer attestation records historical harness results without an exact
source commit or retained raw logs. The conformance fixture now includes `ProductResponse.brands`.
See the [current verification scope](docs/implementation-plan.md#current-revision-and-evidence-limits).

The retained standalone PostgreSQL probe exercises the six original read RPCs. Commerce HTTP checkout passed locally
in both profiles. The mounted Commerce REST and GraphQL lists passed with separate
Product and Taxonomy processes, including retryable Taxonomy outage responses.
The AI GraphQL attribute task passed locally with a separate Product service and
separate PostgreSQL databases. The catalog-read track remains `boundary_ready` pending
the combined deployment capture. [Mounted storefront verification](docs/implementation-plan.md#mounted-commerce-storefront-lists-2026-11-25).
AI `product_copy` uses the Product read and command ports selected by the host and fails
before generation if either is missing. The host enables this write workflow when
both ports are embedded or both use the configured Product gRPC endpoint, so the
revision comes from the authority that accepts the write. A database split still
requires routing the remaining callers and defining how transactions, owner events
and dependent data are handled.
Product publishes a contracts-only build without ORM dependencies in `rustok-product-ports`
(in `ports/`), and composes the standalone service in `src/bin/service.rs` behind feature `service`.
See the [coverage and verification work](docs/implementation-plan.md#fba-deployment-scope-review-2026-11-06).

## Standalone service configuration

Start the provider on an externally migrated PostgreSQL database:

```sh
cargo run -p rustok-product --bin rustok-product-catalog-service --features service
```

Set `RUSTOK_PRODUCT_CATALOG_DATABASE_URL`, `RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN`
and `RUSTOK_PRODUCT_CATALOG_TRUSTED_SERVICE_ACTOR`. Set
`RUSTOK_PRODUCT_CATALOG_SERVICE_TLS_CERT_PATH` and
`RUSTOK_PRODUCT_CATALOG_SERVICE_TLS_KEY_PATH` together. For a local loopback test,
`RUSTOK_PRODUCT_CATALOG_SERVICE_ALLOW_INSECURE_LOOPBACK=true` permits plaintext.
The command service is registered only when both command variables are set:
`RUSTOK_PRODUCT_CATALOG_COMMAND_GRPC_BEARER_TOKEN` and
`RUSTOK_PRODUCT_CATALOG_COMMAND_ACTOR_ID` (a non-nil UUID).
The command credential must differ from the read credential. Product and SKU
deletion fail closed unless both Inventory and Pricing transactional collaborators
are wired. Inventory must prove stock/history cleanup; Pricing must remove every
authoritative price row in the same owner transaction. The standalone profile
does not currently expose these deletion operations without those collaborators.
Catalog reads that must resolve stored tag relations report an unavailable
dependency when Taxonomy is not wired. Without an Inventory provider, published
detail and storefront SKU reads expose zero available units, not unscoped
catalog stock; the existing backorder policy remains effective.

The authenticated catalog read service exposes a typed
`ResolveStorefrontCategorySubtree` for Storefront Index comparison. It returns
the requested live structural root followed by its live structural descendants,
or an empty predicate for a missing, deleted, or non-structural root. The same
resolver backs the Product filtered list. It keeps Product lifecycle
tenant-scoped, resolves parent links through the selected Taxonomy provider,
and refuses incomplete or oversized results rather than dropping the filter.

Set `RUSTOK_PRODUCT_TAXONOMY_GRPC_ENDPOINT` to the Taxonomy HTTPS origin and
`RUSTOK_TAXONOMY_TERM_NAMES_GRPC_BEARER_TOKEN` to the dedicated read credential.
Taxonomy's allowlist must include the Product tenants that use tags. For a
private CA set `RUSTOK_PRODUCT_TAXONOMY_GRPC_CA_CERT_PATH` to its PEM certificate.
An IP loopback HTTP endpoint requires
`RUSTOK_PRODUCT_TAXONOMY_GRPC_ALLOW_INSECURE_LOOPBACK=true`.
Both storefront list ports use the selected provider and fail on a provider outage
when the page contains stored tag relations.
[Taxonomy service](../rustok-taxonomy/README.md#standalone-term-name-service)

Set `RUSTOK_PRODUCT_USE_FLEX_SCHEMA_PROJECTION=true` to select Product's local
Flex schema projection. The service checks that the projection table is present
at startup. Seed each tenant before routing traffic that needs field definitions.
The composition code can call `ProductFlexSchemaProjection::refresh(context,
source)` with the Product database and a Flex versioned read provider. The
provider can use a separate database. Repeated snapshots are idempotent, older
snapshots are ignored, and conflicting snapshots with the same revision are
rejected. The selected profile returns unavailable for unseeded tenants.

On the Flex deployment, configure the Product-owned projection explicitly:
RUSTOK_FLEX_SCHEMA_ENTITY_TYPE=product,
RUSTOK_FLEX_SCHEMA_DEFINITIONS_TABLE=product_field_definitions and
RUSTOK_FLEX_SCHEMA_REVISIONS_TABLE=flex_product_attached_schema_revisions.
Set the generic Flex service credential and tenant allowlist; use the same
credential on the Product client. Flex itself has no Product default.

For automatic refresh from the [Flex service](../flex/README.md#configured-versioned-schema-service),
set `RUSTOK_PRODUCT_FLEX_SCHEMA_GRPC_ENDPOINT` to Flex's HTTPS origin,
`RUSTOK_FLEX_PRODUCT_SCHEMA_GRPC_BEARER_TOKEN` to its schema credential, and
`RUSTOK_PRODUCT_FLEX_SCHEMA_TENANTS` to the comma-separated UUIDs Product should
refresh. Flex must authorize every tenant in that list. The first refresh starts
with the Product listener. `RUSTOK_PRODUCT_FLEX_SCHEMA_REFRESH_SECONDS` defaults to
30 seconds (valid range 1–3600). During an outage, previously seeded tenants
continue to use their last imported definitions. Unseeded tenants receive
`Unavailable` until their first import. For a loopback HTTP endpoint set
`RUSTOK_PRODUCT_FLEX_SCHEMA_ALLOW_INSECURE_LOOPBACK=true` explicitly.
For HTTPS signed by a private CA, set `RUSTOK_PRODUCT_FLEX_SCHEMA_CA_CERT_PATH`
to its PEM certificate.

Restore the revision counters together with their source definitions and reseed
the consumer if the source version history changes.

To publish Index refresh requests, apply
`m20261116_000043_order_product_index_refresh_ledger_commits` and set
`RUSTOK_PRODUCT_INDEX_REFRESH_TENANTS` to 1 to 128 distinct tenant UUIDs separated
by commas. The service polls both the locale and variant ledgers for those tenants.
`RUSTOK_PRODUCT_INDEX_REFRESH_POLL_MS` accepts 100 to 60000 milliseconds and defaults
to 1000. The worker resumes its saved cursors after restart. With Outbox delivery,
start the [standalone Outbox relay](../rustok-outbox/README.md#standalone-relay) if
the main host does not already relay this database. Before binding Iggy, pause
command publishers and finish pending legacy Index refresh rows and Outbox
delivery. Keep their source events available through the drain. Restart the
standalone Product process after the Iggy publisher admits the journal. Both
bundled and external Iggy use the same PostgreSQL writer.


### Standalone Channel convergence

Set the following on the Product process to resolve Channel identities from
the separate [Channel service](../rustok-channel/README.md#standalone-index-identity-service).
Apply `m20261117_000044_order_product_channel_convergence_commits` before enabling
the worker.

| Environment variable | Purpose |
|---|---|
| `RUSTOK_PRODUCT_CHANNEL_INDEX_GRPC_ENDPOINT` | Channel identity service endpoint. Enables the Product convergence worker. |
| `RUSTOK_PRODUCT_CHANNEL_INDEX_TENANTS` | Comma-separated list of 1–128 distinct tenant UUIDs authorized by Channel. |
| `RUSTOK_CHANNEL_INDEX_IDENTITY_GRPC_BEARER_TOKEN` | The dedicated token configured on Channel. |
| `RUSTOK_PRODUCT_CHANNEL_INDEX_POLL_MS` | Poll interval from 100 to 60,000 milliseconds. Defaults to 1,000. |
| `RUSTOK_PRODUCT_CHANNEL_INDEX_CA_CERT_PATH` | PEM CA certificate for a privately issued Channel server certificate. |
| `RUSTOK_PRODUCT_CHANNEL_INDEX_ALLOW_INSECURE_LOOPBACK` | Set to `true` for local plaintext tests. |

The worker uses the Product database's visibility queue, sweep cursor and
lease. It polls Channel over gRPC and processes up to eight Product IDs per
sweep page. If Channel is unavailable, the catalog can start and the worker
retries when Channel returns. A process interrupted during work can resume
after its lease expires. See the [convergence contract](docs/index-sales-channel-relation-convergence.md).

### Index replay and attached values

ProductVariant source refresh uses the Product replay port for exact variant
reads and paginated rebuilds. Set
`RUSTOK_PRODUCT_VARIANT_REPLAY_GRPC_BEARER_TOKEN` on the Product service and on
the Index host that selects the gRPC catalog read profile. Use a credential
distinct from all other Product credentials. A gRPC read profile without the
replay credential cannot load variants for Index. The embedded Index source
uses the in-process implementation of the same port.

Localized Product replay uses `RUSTOK_PRODUCT_LOCALE_REPLAY_GRPC_BEARER_TOKEN`
on Product and on the Index host selecting remote catalog reads. Use a
credential distinct from the variant and catalog credentials. The standalone
Product process must also configure the Channel identity endpoint. A live row
is admitted only after Product verifies the witness against the current Channel
generation. The replay port accepts an exact locale or a paginated scan.

Remote absence watermarks and serving admission still depend on the
shared-database snapshot described in the
[owner read contract](../../../DECISIONS/2026-11-08-distribution-index-owner-read-contracts.md).
The mixed Product refresh stream through Iggy remains an end-to-end gate.

Set `RUSTOK_PRODUCT_ATTACHED_VALUES_READ_GRPC_BEARER_TOKEN` on the Product service
and on the host selecting the gRPC read provider to enable `ReadAttachedValues`.
This credential must differ from both catalog credentials and is authorized only
for this RPC. The host authorizes Flex callers before delegation. The Product
service uses its configured service actor and validates the delegated tenant.
`UpdateAttachedValues` and `DeleteAttachedValues` require transaction-bound
Modules admission. Embedded Product locks the active tenant, composition and
Modules lifecycle cursor before the Product row and checks both Flex and Product
in that transaction. Successful retries on a configured owner replay the receipt
without a new write. The standalone daemon currently has no commit-time Modules
authority: authenticated mutations return `product.attached_values_policy_unavailable`
before receipt admission. A write credential or schema projection is not a
lifecycle authority. Attached reads and other catalog commands are unchanged.
See the [caller contract](ports/README.md#deployment-configuration).

### Schema preflight

The provider does not run migrations at startup. It probes `products`,
`product_variants`, `product_attached_localized_values`, and
`product_index_refresh_causes` before tonic starts listening. The Outbox writer
checks `sys_events`. The Iggy writer checks the admitted journal and the enabled
Index publisher checks for pending rows without Product-owned causal evidence. Commands also check
`owner_operation_receipts`. Apply platform and owner migrations before starting
the service. The daemon publishes through the chosen writer while the
deployment owns delivery workers.

### Attached-value storage cutover

Apply `m20261116_000041_move_product_attached_localized_values` in a maintenance
window with old Product and Flex GraphQL processes drained. The migration moves
Product rows from the historical shared table and rejects further Product inserts
or updates there. Product starts with `product_attached_localized_values` after
the migration. Where the shared table exists, rollback moves the current Product
rows back before restarting old binaries. Resolve any conflicting rows or invalid
tenant/locale data before retrying a refused migration.


## Responsibilities

- Exact Product-owned image references with retain-before-commit, durable postcommit
  release delivery, privileged legacy backfill and diagnostic-only reconciliation.
  [Accepted workflow / open execution gates](docs/media-reference-retention.md).

- Product entities, translations, variant axes, variants, and product-owned migrations.
- PostgreSQL target-schema enforcement removes unused compatibility columns,
  requires Media-owned image identifiers, preserves decimal variant weights,
  and maintains an indexed globally visible storefront page path.
- One Product-owned public-error policy redacts internal database details across
  GraphQL and native admin/storefront transports while preserving stable codes
  and correlation references.
- Native catalog categories, category-bound product forms, reusable product
  attribute schemas, product attribute dictionaries, typed product/variant
  attribute values, and highload-ready category/value projections.
- Typed product attribute value reads and transactional patches validate the
  effective category schema and option ownership, keep localized text in the
  requested translation row, preserve detached values, and publish one outbox
  event per patch request.
- `requiredLocales` is restricted to localized text-like attributes because
  publication actively enforces locale coverage. Invalid base rules and
  schema/category overrides are rejected before they can make effective forms
  unusable; unrelated value-type rule groups remain inert by contract.
- Product publication validates required effective attributes before a product
  becomes active; localized text-like required values need an explicit non-empty
  translation row and option attributes need stored option relations. A
  create-with-publish command applies typed Product and Variant values in
  the same transaction and validates the resulting state before committing.
- Detached values remain visible to product operators after a primary-category
  change and can be explicitly cleared through owner-owned native server
  functions with parallel GraphQL; the service rejects attempts to clear values
  that are still effective.
- Effective product forms expose localized option dictionaries and localized
  group labels with bounded reads; schema/category group creation and
  `group_code` bindings are available over native server functions plus
  parallel GraphQL, and the module-owned admin renders grouped typed editors
  with dirty-field patch semantics.
- Own separate positive monotonic business `revision` counters and Index
  `index_revision` watermarks for Product and ProductVariant. Product document
  writes compare `products.revision`; Product and Product-translation changes
  advance it. Variant update/delete writes compare `product_variants.revision`;
  every ProductVariant row update advances that business predecessor and its
  independent Index watermark. ProductVariant replay uses only `index_revision`.
  Variant insert/delete/move membership also advances the affected parent
  Product revision. The Index watermarks are owner-input source versions, not
  the complete Product Index mutation clock.
- Own retained hard-delete replay state in `product_index_tombstones` and
  `product_variant_index_tombstones`. Physical Product deletion retains every
  current translation locale, direct translation deletion retains the exact
  removed locale, and ProductVariant deletion retains its non-localized key.
  Recreated identities seed both business `revision` and `index_revision`
  strictly above the retained delete before the tombstone is cleared.
- Own append-only `product_sales_channel_index_relation_snapshots` with a
  dedicated monotonic relation epoch, bounded current/change readers,
  idempotent complete-membership replacement, live-Product delete fencing, and
  retained empty membership after Product hard delete. Product still does not
  resolve Channel slugs or depend on `rustok-channel`/`rustok-index`.
- Own append-only `product_index_graph_projection_snapshots`, whose
  `projection_epoch` advances when either retained Product state or resolved
  SalesChannel membership advances. This is the complete Product graph mutation
  clock used by the selected Index source.
- Publish only a neutral `ProductRuntimeSelected` marker for selected
  cross-module composition. The Product crate does not depend on `rustok-index`
  and does not construct generic Index mutations.
- The selected `rustok-distribution` bridge publishes exactly one current
  Product Index contract and one current ProductVariant contract. Product replay
  is locale-aware and enumerates stable `(product_id, locale)` identities;
  ProductVariant replay is non-localized and enumerates stable `variant_id`
  identities.
- The current Product Index graph carries Product identity/scalars,
  `variant_ids` with a many `variants` link, and `sales_channel_ids` with a many
  `sales_channels` link. Product visibility slugs remain Product-owned resolver
  input and are not duplicated as transitional Index fields.
- Product replay uses `projection_epoch` as the full-record mutation
  `source_version`; ProductVariant replay uses its owner `index_revision`.
  Product locale absence uses the same Product projection clock and fails closed
  until the projection matches the current Product watermark.
- The selected distribution composition resolves Product channel visibility to
  current tenant Channel UUID membership and writes only through the
  Product-owned relation store. Unrestricted Product visibility resolves
  against the current tenant Channel identity universe; Channel runtime active
  state remains Channel-owned. This resolver is bounded and convergent, not an
  atomic cross-owner snapshot or continuous event consumer.
- The selected bridge emits `IndexMutation::Upsert` for live owner rows and
  `IndexMutation::Delete` for retained hard-delete identities. The canonical
  Product graph has no parallel Product compatibility source/schema branches.
- The Index-owned bounded multi-pass reconciliation runner can restart these
  sources from the beginning and catch live or retained identities inserted
  behind an earlier cursor. It is explicit and crash-resumable, but it does not
  establish a repeatable-read owner snapshot or close the final-pass
  concurrent-write window. Durable relation convergence triggering, retained
  freshness/equivalence evidence, event-contract admission, tombstone
  retention/purge admission, and authoritative Index cutover remain open.
- Effective visibility is resolved as tri-state overrides with precedence
  `attribute defaults < schema/category overrides < channel settings`.
- Virtual categories use a validated, bounded V1 rule contract over product
  status, primary-category subtree, intersecting price range, stock state, and
  effective locale-neutral product attribute equality/ranges. Materialized
  assignments remain reserved storage until an owner-owned runtime is implemented.
- Catalog category writes preserve a canonical closure projection; deferred
  PostgreSQL constraints reject parent cycles and closure drift at commit.
- Product-owned relation storage for taxonomy-backed tags (`product_tags`).
- Product write-side services and publication lifecycle.
- Responsibility-specific catalog components: commands, queries, product
  projection, tags, typed values, and effective-form resolution remain behind
  the stable `CatalogService` and `ProductCatalogSchemaService` entry points.
- Product-side synchronization of first-class `tags` contract fields with the
  taxonomy-backed dictionary.
- Product-side normalization of first-class `shipping_profile_slug` onto the
  temporary metadata-backed shipping profile contract, without erasing an
  existing metadata-backed profile when the typed field is omitted.
- Product-side ownership of nullable `seller_id` as the canonical marketplace
  identity key that downstream cart/order/fulfillment flows consume; merchandising
  fields such as `vendor` remain display-only and are not used as seller identity.
- Product-side split and locale-aware resolution of Flex attached custom-field
  values. Product stores localized values in `product_attached_localized_values`
  and preserves operational metadata in `products.metadata`.
- Publish a module-owned Leptos admin UI package in `admin/` for catalog CRUD,
  publication lifecycle, and shipping-profile selection.
- Publish a module-owned Leptos storefront UI package in `storefront/` for
  published catalog discovery, handle-based product selection, and
  channel-aware inventory visibility.
- Keep generic catalog price snapshots available for product-owned CRUD and
  discovery flows through the decoupled consumer-owned `ProductPricingPort`
  contract, while treating pricing-authoritative reads as the
  responsibility of `rustok-pricing` surfaces (`adminPricingProduct` /
  `storefrontPricingProduct`).
- Keep product-owned admin/storefront UI aligned with that split by rendering
  catalog snapshot pricing separately from pricing-module previews instead of
  using generic `variants.prices` as resolved pricing.
- Keep storefront shell copy, typed fetch request shape, selected-card labels,
  empty state, and rail presentation state in the framework-agnostic storefront
  core so Leptos remains a host-context/render adapter over native + GraphQL
  transport parity.
- Publish the owner `ProductCatalogReadPort` / `product.catalog_read`
  boundary for catalog-read consumers. The in-process `CatalogService`
  implementation has live PostgreSQL execution evidence. The composed
  `rustok-ai` consumer has live unavailable/deadline degraded-path evidence;
  Commerce checkout currently treats Product as a hard dependency. The external adapter supplies the projection and SKU identity ports. The module
  remains `boundary_ready` until current-revision conformance and the declared
  separate-process consumer/business evidence are retained; Commerce has no
  implicit snapshot or local-provider fallback for a failed selected Product read.
- Product module metadata for runtime registration.
- Product-owned catalog search metadata for optional category filters and
  filterable/sortable attribute controls in admin/storefront search UI. Hosts
  inject those options through composition; search UI does not import product
  internals or negotiate locale itself.
- Product translation title search predicates are not owned by `apps/server`;
  shared ecommerce readers use the owner/foundation search helper instead of a
  host-local `product_search` service. Product list searches are bounded to
  1022 effective UTF-8 bytes. Admin, storefront lists and facets use the same
  tenant-scoped, case-insensitive title predicate: trim outer whitespace, ignore
  blank input, and match literal substrings (including `%`, `_` and `!`).
- The legacy storefront REST list applies public-channel visibility, total count,
  stable ordering and bounded pagination in SQL, rather than loading and
  filtering the entire tenant catalog in application memory.
- `StorefrontProductListQuery` owns storefront filters, sorting, and validated
  page/per-page input as one Product query contract across native and GraphQL
  transports. All SQL-backed catalog lists reject offsets outside the signed
  64-bit database range before querying; deep representable pages are not clamped.
- Storefront catalog cards read at most one image per listed Product directly
  from SQL, then load alt-text translations only for those images. The image
  with the lowest position wins; equal positions use image ID as a tie breaker.

Catalog navigation keeps Product identity independent of localization. Next.js catalog
links and locale recovery carry `product_id`; Leptos catalog links and automatic first-row
preview use the listed Product UUID. Direct handle-only links still resolve normally.
Buyer links, price observations and adds to Cart are pinned to the loaded Product UUID.
Commerce re-resolves the SKU and refuses a different Product before writing a Cart line.
The Product owner still enforces tenant, publication and public-channel visibility; the
Buyer precondition is not a reservation or a promise of cross-owner atomicity. On an identity-pinned
Next.js URL, a slug that resolves to a different Product cannot supply canonical metadata.

## Interactions

- Owns Product DTOs, ORM entities, errors, tables, and migration history without
  a `rustok-commerce-foundation` or `rustok-index` dependency.
- Uses `ProductPricingPort` for decoupled pricing projections and
  atomic price lifecycle operations without direct persistence coupling. Initial channel-scoped
  prices are validated by Pricing against the current tenant's Channel and Variant identities
  inside the same write transaction; duplicate canonical variant/channel/currency seeds are refused.
- Storefront list-price projections include only prices without price-list, region, or quantity-tier
  scope. Pricing resolves the public channel slug to the current tenant Channel identity;
  every stored Channel alias must match that identity. A retired UUID with a reused slug
  cannot shadow current or unscoped prices. Channel-ID-only rows are never treated as
  channel-neutral fallback prices.
- Depends on `rustok-inventory` for inventory-owned bootstrap and availability
  operations.
- Uses `flex-ports` and the shared `rustok-core::field_schema` routines for attached
  definitions and values. The historical generation trigger uses the public
  `flex::cache_generation` helpers. The existing provider-selection contract is
  unchanged; the direct Cargo dependency also supports historical migration replay.
- Depends on `rustok-taxonomy` for shared scope-aware tag dictionary while keeping `product_tags`
  module-owned.
- Publishes registered catalog events through the Events writer supplied by the host. The standalone daemon uses the deployment writer and the shared SQL receipt infrastructure.
- Is consumed by the selected distribution bridge for generic Index schema/source
  composition and Product-to-Channel relation resolution; Index core and server
  replay composition remain Product-agnostic.
- Used by `rustok-commerce` as the umbrella/root module of the ecommerce family.
- Consumed by `apps/admin` through manifest-driven module UI composition.
- Consumed by `apps/storefront` through manifest-driven module UI composition.
- Consumed by `rustok-search` UI hosts through product-owned catalog search
  metadata helpers for category filters and attribute filter/sort controls.
- Consumed through `ProductCatalogReadPort` by Commerce checkout and the
  `rustok-ai-product` support adapter composed by `rustok-ai`. Pricing captures selected Product read/identity capabilities and explicitly
  refuses missing identity or unsupported external SKU authoring. Its native
  transaction collaboration remains separate from the remote read profile.

## Fulfillment capability boundary

The Product read contract exposes a typed `fulfillment_requirement` (`digital` or `physical`) derived from `product_type`; the legacy `virtual` kind is treated as digital as well. While no digital-fulfillment owner exists, the Product write boundary rejects new digital products and transitions from physical to digital. It also rejects new shipping-profile assignments to digital Products and Variants. Existing digital records remain readable and editable as catalog records.

For physical products, Product validates selected shipping-profile slugs against the active Shipping Profile owner and returns the typed requirement alongside the selected slug. It does not yet return an immutable profile-compatibility snapshot. The remaining cross-owner work is a Digital Fulfillment owner and an authoritative profile compatibility contract consumed by Cart and Order. Fulfillment remains conditional on domain data, not a Product module dependency. See [the fulfillment architecture note](../../../docs/architecture/settings.md).
## Entry points

- `ProductModule`
- `ProductRuntimeSelected`
- `CatalogService`
- `ProductCatalogReadPort`
- `ProductSalesChannelIndexRelationStore::commit_observation` commits resolved
  Channel membership, graph projection, and freshness evidence together.
- `services::catalog_schema::resolve_effective_product_form`
- `ProductCatalogSchemaService`
- `admin::ProductAdmin`
- `storefront::ProductView`

See also `docs/README.md`, the Index
[M7 canonical Product graph contract](../rustok-index/docs/m7-product-graph-source.md),
[M7 Product-SalesChannel resolver contract](../rustok-index/docs/m7-product-sales-channel-resolver.md),
[M7 Product tombstone replay contract](../rustok-index/docs/m7-product-tombstone-source.md),
[M7 Product graph projection ledger](docs/index-graph-projection-ledger.md), and
[M7 bounded Product reconciliation contract](../rustok-index/docs/m7-product-reconciliation.md).

The canonical architecture for variant identity and configuration is the
[Unified variant axis architecture](../../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md).
Variants are defined along configured product axes (`product_variant_axes` and `product_variant_axis_values`),
with combination identity (`combination_identity`) and completeness invariants maintained and verified at the
database layer. Current writers use the unified model; that source fact does not certify the absence
of historical tables or externally consumed data in an installation.

## Storefront catalog price ranges

The Product catalog GraphQL inputs accept inclusive decimal-string
`minPrice` / `maxPrice` bounds with one explicit `currencyCode`. The
filter compares the same quantity-one storefront card "from" amount
that is returned on the selected products, not a compare-at price or
a buyer checkout quote. Product matches the full bounded candidate
population before pagination and intersects attribute counts with that
price predicate. The drill-down counter omits its own attribute as usual.

The first path requires embedded Pricing and at most 256 Products
and 2,048 variants in the applicable population. Broader populations
and the standalone Pricing profile fail closed, rather than silently
replacing prices, hiding other pages or showing unfiltered counts.
The Next.js and Leptos catalog sidebars show price controls only after a
positive capability observation from the selected Product owner and channel.
The probe checks the shared drill-down population including all candidate
variants, not the number of items on the current page. Controls use explicit
currency, preserve the other catalog filters, and provide a clear action
even when an older Price URL is no longer supported.

## Native storefront context admission (2026-10-18)

Catalog list, facets, detail/Pricing and search options now require the canonical trusted
`RequestContext` before owner reads. Extractor rejection is no longer treated as an absent
optional context; valid anonymous/no-channel contexts remain allowed. Raw rejection/channel/
locale/correlation payload is removed from affected context diagnostics. See the
[current contract](docs/product-public-error-diagnostic-safety.md#native-storefront-context-admission-continuation-2026-10-18).
This is source-only, unintegrated work: five new negative guard scenarios are unrun;
compilation, host middleware composition and mounted behavior remain maintainer gates.

## Schema/tag read diagnostic continuation (2026-10-18)

Both owner read adapters now reuse bounded Product context/error fact projections instead
of logging raw errors, admission message/code text or identity values. Existing classification,
public envelopes and read admission are preserved. See the [current contract](docs/product-public-error-diagnostic-safety.md#schema-and-tag-read-diagnostics-continuation-2026-10-18).
Eight scoped source guards and four-file formatting/idempotence pass; three new Rust scenarios
are unrun. Compilation, log capture, runtime and broader Product diagnostics remain open.

## Storefront attribute warning safety (2026-10-18)

Unsupported-type/missing-scalar projection warnings now retain bounded shape only, without
stored identity/code/type/error payload. Existing best-effort omission and valid false/zero/
localized formatting semantics are preserved. See the [current contract](docs/product-public-error-diagnostic-safety.md#storefront-attribute-degradation-diagnostics-continuation-2026-10-18).
Six scoped source guards and one-file formatting/idempotence pass; four new Rust scenarios
are unrun. Compilation, captured tracing and mounted projection execution remain open.

## Storefront HTTP read warning safety (2026-10-18)

The compatibility read port now logs bounded context/error shape and pagination failure flags,
not caller identity strings or exact rejected page inputs. Existing HTTP classification,
visibility and pagination behavior are preserved. See the [current contract](docs/product-public-error-diagnostic-safety.md#storefront-http-read-diagnostics-continuation-2026-10-18).
Six scoped source guards and one-file formatting/idempotence pass; two added Rust scenarios
are unrun. Compilation, captured tracing and mounted HTTP execution remain open.

## Catalog command diagnostic safety (2026-10-19)

Seven Product command-boundary events now use canonical context/error facts instead
of caller correlation/tenant strings, Product UUIDs and raw receipt/admission codes.
Public mapping, write admission, request fingerprints and receipt replay/finalization
are preserved. See the [current contract](docs/product-public-error-diagnostic-safety.md#catalog-command-diagnostics-continuation-2026-10-19).
Six scoped source guards and Rust formatting/idempotence pass; two new Rust scenarios
are deliberately unrun. Compilation, tracing capture and transaction/runtime gates remain open.

## Known Limitations / Pending Implementation

The [native catalog deletion prerequisite](docs/product-lifecycle-collaboration.md#catalog-deletion-retention-2026-11-01-source-only)
now refuses any Inventory reservation/shipment/return history and individually nonzero stock
counters through both real Product callers. Positive tenant/item proof, bounded complete plans,
shared locks, exact conditional effects and rollback are implemented in source; 31 Rust/10 Node
definitions remain uncompiled/unrun. Migration I026 only adds history-reference indexes and is
unexecuted. Finite native/HTTP/GraphQL policy is synchronized, but actual Next/Leptos/transport
execution and full actionable recovery parity are unverified. Leptos remaining CRUD still uses
the generic GraphQL gateway/redaction and non-durable retained CRUD keys. This is not a general
SKU-retirement/disposal workflow, Inventory Index tombstone or Product step-8 certification.

The [variant-axis continuation](docs/implementation-plan.md#variant-axis-continuation-2026-10-29)
is **in progress**, not a certified Product cutover. Source now preserves binding policy on
rebind, validates eligibility/defaults and effective inherited/clone policy, refuses schema
changes that invalidate existing Products under a transaction fence, and creates axes plus
selected sparse SKU tuples atomically through the existing create command. Next and the routed
Leptos editor carry these inputs; standalone SKU creation carries assignments.

No tests were run for this continuation, as requested by the maintainer. Rust compilation,
PostgreSQL concurrency and mounted-client execution remain unverified; expanded Next UI/host
checking is blocked by the incomplete dependency graph. Only scoped TypeScript core checking,
source formatting, JavaScript syntax and whitespace checks passed. The architecture gate still
requires unavailable `cargo metadata`; ADR verification also reports existing registry/metadata/heading inconsistencies outside the unified-axis ADR.

Existing-axis preview/reassignment/CAS and bounded sparse combination picking have source
implementations linked below, not runtime sign-off. Attribute/option update/archive/restore now
also has a selected-owner, receipt-bound source implementation with both admin clients. Storefront
tuple selectors and cross-owner Pricing/Inventory/Channel/Index/Cart/Order/Media/Fulfillment
evidence remain unfinished. Taxonomy reparent concurrency and realistic tenant
snapshot/lock cost need verification. Axes and standalone SKU creation now have shared durable
Leptos recovery in source, with Next parity. Other in-memory retained lifecycle keys remain
non-durable; Product create and remaining CRUD still use the GraphQL lifecycle gateway. Native
standalone creation is not a general native CRUD cutover. Remaining initial/schema copy
localization and runtime recovery verification stay open.
The mounted Leptos SKU section intentionally has no destructive retirement action. The source-only
native deletion guard is not a general retirement workflow or permission to enable that UI.

Only source consumers were inventoried. Installed rows, FKs, migration application history and
external callers are unknown. No canonical model/table or historical migration was removed or
rewritten. Active attribute options, compatibility snapshots, replay journals and owner links
must not be retired based on their names. See the plan for the retained-source inventory,
explicit remaining work and maintainer checks.

## Existing-axis reconfiguration

The selected `ProductCatalogCommandPort` provides a read-only bounded preview and the existing
receipt-bound `set_variant_axes` applies a proposal-specific CAS with optional full SKU tuple
reassignments. Variant/configuration UUIDs remain stable and no SKU/stock/removed-axis EAV is
silently deleted. Next and Leptos include explicit review and immutable axes-request recovery
in source. This is not a completed storefront/retirement cutover or runtime certification:
see the [owner contract and release gates](docs/variant-axis-reconfiguration.md).

## Bounded sparse combination picking

Both admin clients now browse configured allowed-value combinations in 12-row pages, refusing
spaces above 4096 and invalid/oversized membership instead of claiming availability. Local
filters do not alter axes; one explicit pick adds one local initial row or fills only the saved
SKU form's full tuple. Saved SKU lists display actual assignments. No Cartesian SKU batch,
inferred price or stock movement is created. Blank price is absent, while explicit zero remains
a price. The canonical owner still validates and writes through the existing commands.
See the [workflow, bounds and unexecuted gates](docs/variant-combinations.md). Source implementation
is not Rust/mounted-client certification; no tests were run.

## Standalone SKU recovery

Both admin clients freeze complete input, caller key, original locale and authenticated scope
before IO, recover without Product GET and retain terminal input for explicit correction. Next
extends the existing Product journal; Leptos shares the axes journal/browser adapter and selects
native JSON or GraphQL before IO. Unknown outcomes never rotate or retarget the saved request.
The Product owner enforces at most 64 price rows per variant for create/update and every initial
variant in Product creation. Standalone SKU membership create/delete advances the live Product
revision once; existing-row edits advance the SKU business revision only. A Variant UUID is an
identifier, not a Product revision acknowledgement. No receipt format changed.
See the [bounded owner contract and unexecuted gates](docs/variant-axis-reconfiguration.md#standalone-sku-creation-and-recovery).
This is source implementation, not runtime or cross-owner certification; no tests were run.

## Attribute and option lifecycle

The existing schema read/write ports now expose bounded archived-inclusive definition reads and
one `update_attribute_definition` command for presentation update/archive/restore. Stable IDs,
codes/storage shape and SKU/EAV/Pricing/Inventory links are not replaced or deleted. Archive
rechecks current bounded references under the schema fence and records typed refusals; restore
does not cascade. Exact-copy semantics, deferred default hints, bounds, locks and the non-monotonic
state fingerprint are specified in [ADR §10c](../../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md#10c-attribute-and-option-definition-lifecycle).

Next and mounted Leptos use `attribute_id`/`option_id`, dedicated scopes in their existing caller
journals, exact unknown replay independent of dictionary GET, and terminal-only explicit Fresh.
Missing IDs remain visible/uneditable, not replaced by the parent/first option. Native and GraphQL
select the same installed owner capability before IO. Regression and ignored PostgreSQL sources
are added but **no tests were run**; Rust compilation, SQL, mounted clients and installed-state
inventory remain unverified. This does not finish general CRUD durability or storefront/downstream
cutover. See the [write boundary](docs/write-boundary.md#attribute-and-option-definition-lifecycle).

## Pricing identity collaboration (2026-10-29)

`ProductVariantIdentityReadPort` provides tenant-scoped Variant-to-Product UUIDs for
Pricing, without loading merchandising/attribute/media/inventory projections per
SKU. `read_variant_identities` accepts 1–256 unique non-nil SKU IDs and optional expected
Product membership, preserving request order or refusing the entire read.
`list_product_variant_identities` accepts an already selected page of at most 48
Products and refuses more than 256 SKUs per Product. Only identity columns are read.
This is not a public discovery API, visibility bypass or SKU reservation; public
Product visibility and cart/checkout revalidation remain their existing owners.

Pricing's bounded batch/snapshot/source contract is in its
[crate API](../rustok-pricing/CRATE_API.md). Both Next.js and Leptos storefronts
implement sparse SKU selection, URL-owned SKU/quantity and context, live quote
refresh, and Commerce's guarded Cart handoff in source. The
[buyer handoff and release gates](docs/implementation-plan.md#buyer-source-implementation-and-handoff-2026-10-30)
separate that implementation from still-unverified mounted buyer behavior,
backend concurrency, and selected remote capabilities.

Product's unscoped Inventory projection now carries the current tenant. Inventory verifies the
complete Variant/parent set and every saved level's location before returning a quantity: foreign
or missing location bindings fail closed instead of leaking another tenant's stock or appearing
as a misleading zero. Archived same-tenant locations remain in admin totals for reconciliation;
public-channel projections exclude them only after the same ownership proof. The existing
legacy Product scalar fallback for variants without an Inventory item is unchanged.

## Canonical quantity writer prerequisite (2026-11-01; source only)

Native set/adjust and Product's real quantity-update hook now delegate to one Inventory-owned
bounded plan: current tenant/actor/SKU, saved positive identities, complete 4096 levels, original
location/current binding proof, checked signed arithmetic and exact effects. Quantity is global
available stock; only the existing active owner-default level's stocked counter changes.
Reservations/incoming/history/metadata/other locations are preserved. Missing state refuses;
no-op stock plans are read-only. Existing v1 stock notifications are preflighted and canonically
published on the same transaction; no negative snapshot is clamped or wire-broadened.

See the [source packet](../rustok-inventory/contracts/evidence/quantity-writes-source.json) and [owner contract](../rustok-inventory/CRATE_API.md#canonical-quantity-writes-2026-11-01-source-continuation).

### Known Limitations / Pending Implementation

33 Rust/10 Node focused definitions remain uncompiled/unrun; direct source checks are not SQL,
concurrency, client or runtime evidence. Native stock commands remain non-idempotent and current
Inventory client redaction is unchanged. No baseline, revision/tombstone, generic Index, full
Next/Leptos recovery parity or Product step-8 readiness is claimed.

## Inventory source-history continuation (2026-11-01; source only)

Native Product fresh bootstrap, quantity and exact guarded deletion now participate in the
[Inventory-owned baseline/revision journal](../rustok-inventory/CRATE_API.md#inventory-source-history-2026-11-01-source-continuation).
The bootstrap helper requires the actual caller transaction. A building baseline rejects actual
stock/identity effects, while stock no-op remains read-only; new source provenance failures use
conservative nonterminal storage/infrastructure envelopes, not terminal Product validation.
Existing Product receipt/rollback/publication stays authoritative; no Product revision substitutes
for an Inventory version and no Inventory-triggered Product refresh is added.

### Known Limitations / Pending Implementation

18 Rust/8 Node new source-history definitions are uncompiled/unrun. Baseline activation is an
explicit creator-actor-bound native Inventory API, with no operator HTTP/GraphQL/Next/Leptos
cutover, automatic reset or actor reconstruction. Canonical publication/relay was pending at
this handoff; the continuation below adds that source slice. The selected consumer source continuation below supersedes the missing Distribution/Index
source/event/worker code boundary; recovery/runtime gates remain open. No step-8 readiness is promoted.

## Inventory canonical source delivery (2026-11-02; source only)

Fresh Product/Variant bootstrap and both guarded deletion paths now forward the current actor
explicitly. Inventory writes its own retained change UUID/positive revision or tombstone fact
on the same caller transaction; Product refresh revisions/causation remain independent. Final
baseline activation is canonical, but staged pages never announce ready SKUs. Required Inventory
module handling refuses unmatched broker-only success; Product remote-only routing is preserved.
[Owner evidence](../rustok-inventory/contracts/evidence/source-delivery-source.json) lists 26 new
Rust/10 Node definitions, all uncompiled/unrun. The selected-consumer continuation below now authors current-authority source/initial enqueue/
worker composition. Full operator-client recovery/runtime verification remain open; no step-8 promotion.
Historical migrations and release digest remain unchanged. No live baseline before real handlers
and operator preflight/recovery; missing older facts are not fabricated from status/journal.

## Selected Inventory Index consumer (2026-11-02; source only)

The [selected Distribution bridge](../rustok-distribution/docs/inventory-index.md) now authors
`inventory-stock-primary` / `rustok-inventory/stock`, real sealed Changed/activation listeners,
current authenticated native reads, durable generic persistence before Changed success and
original-baseline-UUID replay enqueue before activation success. The canonical Index runtime
registers bounded generic ModuleWork replay with exact job/checkpoint fences; no event actor,
baseline creator, receipt, journal or saved claim grants source authority. Old redelivery keeps
the currently loaded owner's immutable mutation UUID. Product/other remote consumers remain.
[Current source evidence](../rustok-inventory/contracts/evidence/source-index-consumer-source.json)
supersedes only the missing-consumer-code boundary of preceding source handoffs.

### Known Limitations / Pending Implementation

The runner still parks page failures terminally. Automatic failed-job backoff and authorized
original-job recovery remain unwired; crash/lease expiry and successful bounded yield resume
without UUID/checkpoint replacement. Lease attempts are not failure-only counters. Real credential/
policy/secret rotation, schema/digest/backend/concurrency/broker/restart/deployment evidence and
full native/HTTP/GraphQL/Next/Leptos operator recovery remain pending. No historical delivery is
fabricated; no live baseline/cutover before preflight/recovery. Tests/build/SQL/migrations/runtime
were not executed. Source/worker presence or initial enqueue is not Index or Product step-8 readiness.

## Catalog filter and facet consistency (2026-11-23; source only)

Product's catalog reads now use a case-normalized title substring predicate on both
SQLite and PostgreSQL while preserving literal wildcard escaping and the tenant
correlation on translation rows. For attribute dictionary selections, both option
UUID and option-code lookup enforce the same Product attribute identity, tenant,
non-detached value and non-archived option constraints. Select/multiselect facet
buckets use the same active-option constraints so they cannot offer an option the
corresponding list filter will ignore. The changes affect the shared owner read
semantics used by storefront and admin, native and GraphQL; authored regressions
are **not run**, and SQL/runtime verification remains with the maintainer.

### Shared Category SEO metadata read

The shared Taxonomy SEO target reads Product Category SEO copy through the
host-registered embedded Product reader for the effective Taxonomy locale. Meta
fields supply the domain fallback and template inputs; explicit SEO overrides and
generated templates retain precedence. Missing Product reader or PostgreSQL read
failure is an error, not empty copy. SQLite has no Category SEO store by design.
Separate-process binding, public category admission, sitemap, image projection
and end-to-end verification remain open.


### Brand association admission

New or replaced nonempty Brand assignments require the selected
[`BrandReferenceReadPort`](../rustok-brand/ports/README.md) within the same native
Product transaction. Unknown, inactive, foreign-tenant, or unavailable Brand
identities cannot be written. Empty associations and updates that omit brands
do not require Brand. Standalone Product service has no configured native
Brand authority and refuses new nonempty Brand associations. In native composition,
required BrandDeleted delivery invokes Product-owned bounded cleanup transactions,
with deterministic primary promotion and normal Product revision/Index refresh.
The receipt is idempotent through absence of the deleted link. Legacy dangling links
and remote Product lifecycle remain open in the implementation plan.
