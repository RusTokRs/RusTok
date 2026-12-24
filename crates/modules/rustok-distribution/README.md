# rustok-distribution

## Internal Product Search pilot

`product_search::search_pilot_product_catalog` (with `mod-product`) rehearses
the embedded catalog-only operation for one deployment-selected scope.
Without a supplied scope it is off. It uses the host's trusted
`RequestContext` and requires the exact tenant, Channel UUID, current slug
and effective locale; the live owner checks still run inside the ranked
snapshot. Distribution consumes a selected ProductNamedSearchReadPort
specialized to the host's borrowed transaction and Channel collaborator, not
a concrete Product CatalogService. The admitted session binds Channel, tenant
and locale; pricing quotes and copy freshness stay in that same snapshot.
Effective internal price filtering requires a separately selected native
Product pricing reference. The base-price pilot does not manufacture one.
The host explicitly selects the native Channel transaction capability; an
explicitly absent Product/Channel slot does not fall back.
The query input is not a scope selector. The pilot uses the default
complete limit (512 Products, 4,096 SKUs), a five-second deadline, and no
fallback to another corpus or budget. It accepts channel base-price and stock
filters, not price-list selection. This is not an installed route or an
audience-policy decision; its raw Search result is internal only.

`search_storefront_product_pilot` is the common response boundary for
GraphQL and native Leptos. It only admits a Commerce source declared
public in the existing Search audience registry. Missing, undeclared, and
gated sources refuse the entire query; gated eligibility cannot be applied
after totals and facets. The response contains Product ID, title, canonical
link, exact total, and requested SKU-axis facets only. The GraphQL operation
`storefrontProductCatalogSearch` requires the host to explicitly install the
provider returned by `storefront_product_catalog_provider` in
`ModuleRuntimeExtensions`. It also requires the host's effective Search
enablement and the shared storefront Search quota. Default composition leaves
the provider absent; neither field nor server function enables the pilot.
Both consume the same host quota namespace and key; the native host attaches
the limiter after the HTTP runtime initializes it.

## Purpose

`rustok-distribution` assembles the module registry selected by a RusToK
distribution build.

The native `mod-cart` feature includes `mod-tax`, `mod-region`, and `mod-fulfillment` and registers these owners before Cart. `mod-tax` can be selected independently and is not part of the unconditional kernel.

## Responsibilities

- Own compile-time module selection and `ModuleRegistry` composition.
- Own explicit compile-time cross-module adapter selection. The
  `ai-translation` feature requires both owner modules and publishes only the
  Translation-owned lazy machine-translation factory through neutral runtime
  extensions. The production server profile selects this bridge; when the
  deployment result keyring is absent, the factory resolves to no machine
  provider and leaves manual Translation workflows available.
- Generate the deterministic Cargo dependency fragment, promoted-module
  registry source, and machine-readable composition manifest consumed only in
  immutable static-distribution CI workspaces.
- Provide the same selected registry to HTTP hosts and standalone operations.
- Register Social Graph only under `mod-social_graph`, with Index integration.
  Profiles selects this owner through its declared dependency; the server's
  feature additionally enables GraphQL and the broker consumer.
- Select the direct Flex dependency and registry identity only under `mod-flex`;
  Docs selects Flex. Other consumers and host code can still link Flex
  transitively; this does not establish physical absence from a complete binary.
- Forum selects Content, Media and Taxonomy (Events is Core). Page Builder
  remains independently selectable for the optional builder integration.
- Keep routing, lifecycle, command providers and domain logic outside this crate.
- Keep executable hosts capability-neutral: they call
  `build_runtime_extensions(...)` and never import selected bridge types.
- Compose the native Product and Channel Index projections published by their
  owners. Distribution owns the adapter registration and maps published rows
  into Index records. The owner SQL is composed in the same PostgreSQL
  statement or existing repeatable-read transaction.
- Bind ProductVariant replay through the Product owner port. The Index schema
  and mutation mapping are shared by the embedded and gRPC deployments.
- Compose the native Taxonomy adapters for Product and Groups. The adapters keep
  transaction-bound calls on the consumer's transaction while Taxonomy owns the
  queries and mutations.

## Historical Notifications intake compatibility

The `mod-notifications` distribution feature exposes
`notification_intake::notification_intake_decoder()` for SQL and acknowledged
Iggy intake. Its four historical canonical claim mappings stay present even
without the producer runtimes so previously registered obligations are not
lost. There is no Forum or Messenger dependency or business state access.
The Notifications owner continues to own receipts and rejections; the
executable server owns transport lifecycle. Adding new native claims needs a
separate generic owner declaration and durable admission contract.

## Interactions

- `apps/server` uses the registry for HTTP host composition.
- Standalone operational adapters use the same registry without importing
  `apps/server`. Blog scheduled writes attach a host admission through
  `attach_standalone_blog_admission`, which resolves the locked serving
  composition and lifecycle cursor through Modules and checks compiled registry
  and package metadata. An already supplied host admission is preserved.
- `rustok-installer` receives the trusted `composition_identity()` through its
  CLI and HTTP hosts; installer plans never accept this identity from a wizard.
- Module CLI adapters remain owner-local and are aggregated separately by
  `rustok-cli-registry`.
- `rustok-modules` supplies an owner-validated, digest-pinned distribution work
  item to `generate_static_distribution`; the generator performs no source
  fetching, compilation, publication, or runtime mutation.

## Documentation

- See [CRATE_API.md](CRATE_API.md) for full contract specification.

## ProductVariant replay verification

The source maps Product's replay port into the public `rustok-index-ports`
schema and mutations. Host registration still selects the existing embedded
or remote Product binding. The schema version, cursor and replay UUID domain
are unchanged.

Build `rustok-product-catalog-service` with Cargo's `service` feature. Set
`RUSTOK_PRODUCT_VARIANT_REPLAY_TEST_BINARY` to the binary path and
`RUSTOK_MIGRATION_SMOKE_ADMIN_URL` to a disposable PostgreSQL connection whose
role can create databases.

```sh
cargo test -p rustok-distribution --features mod-product --lib standalone_product_variant_replay_materializes_in_a_separate_index_database -- --ignored
```

The fixture starts the standalone Product process and creates two databases.
It checks replay pagination, tenant scoping, credential grants, mutation identity
parity with the embedded port, the minimum revision fence, and the persisted Index
record through creation, update, and deletion.

## Independent-store display tags

The combined `bash scripts/verify/run-index-m8-evidence.sh` run provisions
separate Product and Index PostgreSQL databases and uses live loopback gRPC
for post-page Product tag reads. It checks bounded ordered batches, owner
label changes, withdrawal, and a real Product database lock and outage.
The disposable PostgreSQL role needs `CREATE DATABASE` for this phase.
This is non-serving evidence; tags never determine page membership or totals.

## Localized record Index bridge

The `localized_record_index` adapter composes replay and live refresh for native
owners that register `rustok-api::localized_index::LocalizedIndexSource`. It
derives a tenant-scoped, locale-required schema and maps the owner's revisioned
results to Index mutations through the owner read port. The Index lifecycle
registers a listener for the owner's module and entity. A sealed
`index.localized_record.refresh_requested` fact supplies the tenant, record and
minimum committed revision. The listener reads every exact translation in one
owner snapshot and acknowledges delivery after persisting all copies. Each copy
uses the same deterministic mutation identity as replay, allowing partial
delivery to resume safely. The reader binds to either the embedded owner or a
remote owner over its read-only gRPC replay port. A remote owner outage leaves
delivery retryable through the same relay and consumer.

Embedded public query admission combines the owner's current
publication, exact locale and revision with the control plane's explicit
enablement and discovery setting in the same PostgreSQL snapshot as the page
and exact count. Generic Index queries deny remote rows. A remote registration
with a discovery setting can also publish a typed public browse and detail
reader. It checks tenant discovery and the Channel owner port, then verifies
exact candidate revisions and current titles through the remote owner. Its
continuation token protects the identity of inspected but inadmissible rows.

The remote registration also contributes a Search source and audience
policy. Search and Index consume the same sealed refresh fact and use the
same read-only gRPC owner. Search keeps its ranked corpus in the host
database and verifies exact current owner copies before serving them.

The optional storefront Cache binding stores only detail titles in the host's
bounded Cache runtime. Each request first checks tenant and Channel policy and
asks the owner for the current published revision of the exact locale. A hit
matches that revision and request identity. A miss fills only from a matching
owner copy. The host rechecks tenant and Channel policy before returning data.
An owner outage remains a public operation error even with a warm cache.

## Selected Inventory Index bridge

When the actual Inventory module is selected, Distribution contributes its native
`inventory-stock-primary` / `rustok-inventory/stock` schema/source and real sealed event listener
through existing catalogs. Auth supplies current authenticated service read contexts; Inventory
owns source history; Index owns all derived persistence/job/checkpoint effects. Neither host nor
Distribution queries Inventory tables. See the [actual contract/configuration](docs/inventory-index.md).

## Known Limitations / Pending Implementation

Both Product replay sources select the owner port for an independent Product
database. Absence and query admission still require the embedded snapshot.
The mixed Product refresh stream and storefront queries still need separate
end-to-end verification. See the [owner read contract ADR](../../../DECISIONS/2026-11-08-distribution-index-owner-read-contracts.md).

The Inventory bridge remains uncompiled and unrun. Current page failures park terminally. Automatic
failed-job backoff/original-job operator recovery is unwired. Real service credentials/current
policy, backend/concurrency/broker/restart/deployment and full cross-client recovery remain open
in the existing [Inventory](../rustok-inventory/docs/implementation-plan.md) and
[Index](../rustok-index/docs/implementation-plan.md) plans. Source selection and durable initial
enqueue are not runtime verification, readiness or Product step-8 completion. No stock transport/
UI surface or missing historical publication is fabricated by this bridge.

## Optional AI Order binding

With `mod-ai` and `mod-order`, `build_runtime_extensions` installs one
read-only factory when both owners are registered. See the
[conversion example](../../../docs/modules/module-presets-plan.md#ai-order-worked-example).

## Staged Category Media release listener

The staged binding now supplies a named `taxonomy_category_media_release`
EventHandler from the exact selected Media pair. It accepts only the validated
sealed committed-detachment fact; calls Media release for the exact tenant,
Taxonomy namespace, assignment and asset; then confirms absence by exact lookup.
Failures return a handler error and do not acknowledge delivery. The same
assignment/asset uses the same release key on replay. Registration into the
boot-owned dispatcher and the authorized Media service identity remain pending;
no publisher or subscriber is active. Regression definitions are unrun.

Staged administrative cleanup accepts only an exact retired, never-committed
journal identity, checks the permanent assignment registry and live slot
absence, and mints an opaque Taxonomy proof for the selected Media cleanup
port. The explicit Distribution maintenance adapter requires prior deployment
admission of the permanent Media generation fence; ordinary port presence
does not establish this. It uses a separate stable cleanup receipt key and
confirms current absence after release. No database transaction crosses Media
I/O. A failed/unknown result leaves Retired; a successful confirmation records
the operator in the journal and inventory reports Released. Replay after a
local unknown commit is safe under the same admitted authority. Already
retired identities can be cleaned even if the Category is gone; retirement of
previously unretired deleted-category attempts remains open. Released history
is not current Media evidence after an authority change/restore and does not
permit tenant deletion. Migration rollback refuses to discard cleanup evidence.
No admin transport, automatic runtime activation, or old-writer cutover is
enabled. Source regression definitions are unrun.
