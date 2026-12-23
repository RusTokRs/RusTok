# rustok-brand

Brand catalog, manufacturers, media presentation, and category scoping for the RusToK platform.

## Purpose

The `rustok-brand` module provides dedicated brand/manufacturer management (slug, logo media ID, banner media ID, localized names and descriptions, website URL, category scoping, and custom metadata). Product-to-brand bindings are canonically owned by `rustok-product::product_brands`.

See [CRATE_API.md](CRATE_API.md) for the verified public crate API specification and platform capability bindings.

## Responsibility Zone

The module boundary strictly owns:
- Persistence and migrations for `brands`, `brand_translations`, and `brand_categories` tables.
- Multi-tenant data isolation on all brand queries and mutations.
- Unique slug constraints per tenant (`UNIQUE (tenant_id, slug)`).
- Localized translations lifecycle for brand names and descriptions.
- Category scoping (`brand_categories`) with featured brand ordering.

## Integration

- **`rustok-product`**: New associations require the selected storage-free [BrandReferenceReadPort](ports/README.md) in the Product transaction. Empty assignments need no Brand provider. Native reads for directory/metadata still use the runtime BrandReadPort. Brand create/update/delete write sealed lifecycle facts in the same transaction. Required BrandDeleted delivery invokes the selected Product owner; missing delivery or a failed Product cleanup is retryable.
- **`rustok-media`**: References media assets (`logo_media_id`, `banner_media_id`).
- **`rustok-commerce`**: Exposes brands via GraphQL queries and mutations.
- **`rustok-product-admin`**: Embedded brand selector and management in catalog administration.

## Verification

- Module contracts and SQLite owner scenarios: `cargo test -p rustok-brand --lib --test brand`.
- PostgreSQL profile: see the [owner verification plan](docs/implementation-plan.md#verification).
- GraphQL surface tests: `cargo test -p rustok-commerce --test graphql_surface_regression`.
- Manifest validation: `cargo xtask validate-manifest`.
- Module layout and wiring: `cargo xtask module lint brand` (see outstanding admin findings in the owner plan).

## Related Documentation

- [`docs/README.md`](docs/README.md): Detailed module runtime contract.
- [`docs/implementation-plan.md`](docs/implementation-plan.md): FFA/FBA status, invariants, and roadmap.
- [Product Catalog Documentation](../rustok-product/docs/README.md).


The Next.js brand detail route reads the active brand by slug, then requests published
catalog pages by its UUID via Commerce GraphQL. Before calling Product, the
brand-filtered catalog validates the exact active Brand in the current tenant and
requires Brand and Product to be enabled in the selected channel. Product owns
membership and counts; primary and collaborating assignments both match. A
provider failure is not a zero count. The storefront asks for `logoImage { url }`: Commerce reads the deployment-selected
Media public image descriptor under the current tenant and verifies the returned asset identity.
An absent or failed logo falls back to initials without hiding either the brand or its products.
Logo URLs are not fabricated from Media IDs or storage paths.

On create or replacement, Brand validates the logo through the same public Media
descriptor contract as the storefront before starting its write transaction. Missing,
foreign-tenant, non-image, or non-public assets cannot become new logo assignments.
A temporarily unavailable Media provider rejects that assignment without changing the
brand. Omission preserves an existing logo and explicit clearing needs no Media call.
This is admission-time validation, not a retention guarantee after the save.
