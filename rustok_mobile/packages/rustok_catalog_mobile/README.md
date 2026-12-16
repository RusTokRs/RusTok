# RusTok Catalog Mobile

Module-owned Flutter package for customer-facing catalog, product, cart and checkout surfaces.

## Responsibilities

- Render a paginated catalog through the canonical Product owner and product detail with backend-provided variant IDs. A failed next page preserves loaded products and retries the same page; a failed refresh keeps the prior snapshot. List items without a variant open product options rather than treating the product ID as a variant.
- Render cart and order summary, including add/start/update/remove cart actions, and checkout with delivery selections, customer data and retry.
- Render the product brand line and the optional `Same brand` rail: the detail transports `brands`/`primaryBrand` and admits exactly one valid primary link (web's `admittedPrimaryBrand` rules), the `Brand:` line opens the filtered catalog, and the rail reads one brand-scoped page (1x9) client-filtered to active published siblings with the current product excluded and an 8-card cap — failure or emptiness hides it.
- Render the optional in-catalog brand directory (`storefrontCatalogBrands`): the section hides entirely on absence or failure, the `Find brands` search travels as `brand_search` (parsed to 128 control-free UTF-8 bytes), entry rows admit canonical UUIDs with web's duplicate-cancels semantics, the `Brand filter` chip removes `brand_id` and resets the page, and a malformed `brand_id` route fails closed with the not-found copy.
- Render the brand directory page (`/brands`) and brand detail (`/brands/:slug`) with web copy verbatim: a failed directory read is the unavailable state, never an empty one; inactive brands read as absence (`Brand not found`); the hero carries `Official Brand`/`Official Website` and the brand-scoped product grid (24 per page) keeps the brand visible with `The catalog is temporarily unavailable. Try again later.` when the products read fails.
- Render the shop landing surface: the `ShopScreen` chrome (title/intro, catalog search form → `/search?q=`, `Browse catalog` CTA) around the section-home decoration, the `ShopCatalogFallback`/`ShopCategoriesBlock` category entrances (shop-preview directory, owner-order card walk under the 8/3 root/child limits, duplicate/blank rows invalidated, missing parents never inferred), the `ShopNewProductsBlock` newest-published rail (arrival count 4/8/12, optional authored category with the `Category: …` chip and `View all products`), the retryable `ShopOverviewUnavailable` state, and the removable `Category filter` chip with the `categoryCatalog` filter read on `/products?category_id=`.
- Own the storefront catalog/cart/checkout transport: `GraphQlStorefrontCatalogRepository` and `GraphQlStorefrontCheckoutRepository` keep the module's GraphQL documents, response admission and cart/order reference assertions. The host supplies only the shared `GraphQLClient`, the resolved locale and the durable cart reference store.
- Own the cart reference record (`cart_id_store.dart`: `StorefrontCartIdStore`, `SecureStorefrontCartIdStore`, `DurableStorefrontCartIdStore`, file/in-memory persistence and the tenant-scoped key) and the checkout attempt journal (`checkout_attempt_store.dart`). Durable writes go through the platform `SecureValueStore` capability (`app_storage`); the module never instantiates a storage backend.
- Keep loading, empty and error states in the package and avoid admin/operator affordances.

## Interactions

- `apps/rustok_frontend_mobile` mounts `StorefrontCatalogScreen`, `StorefrontProductScreen`, `StorefrontCartScreen`, `StorefrontCheckoutScreen`, `BrandsScreen` and `BrandScreen`.
- The host overrides `storefrontCatalogRepositoryProvider` and `storefrontCheckoutRepositoryProvider`, and supplies cart reference and navigation callbacks. It may supply `CheckoutAttemptStore` to persist retry proof across screen restarts; without it, the package retains the key only in the current checkout screen. The optional `CheckoutAttemptRecovery` capability lets checking-out/completed carts reuse saved proof without creating a new checkout; users re-enter the original details instead of persisting contact data. `onConfirmed` may return a future; confirmation remains visible even if host or retry-proof cleanup fails, and both cleanups run independently.
- Hosts may throw `CheckoutSubmissionFailure` for explicit owner retry advice. Retryable failures pin the exact submission; non-retryable failures hide the retry action and direct users to Orders when available. Both retain proof until a confirmed order is received. Unknown failures remain ambiguous and retain the same retry identity.
- The host wiring (`apps/rustok_frontend_mobile/lib/wiring/storefront_catalog_wiring.dart`) selects the shared GraphQL client, the locale and the cart reference backing; no Catalog document or response mapping lives in the host.
- The documents keep using the canonical storefront search, product, cart and checkout surfaces.

## Entry points

- `lib/rustok_catalog_mobile.dart` — public exports.
- `lib/src/catalog_repository.dart` — catalog/cart repository boundary and Riverpod providers.
- `lib/src/catalog_screens.dart` — catalog, product, cart, brand directory and brand detail screens.
- `lib/src/brands.dart` — brand directory/detail DTOs plus the web-parity `brand_id`/`brand_search` query parsers.
- `lib/src/product_summary.dart` — UI-facing product/cart DTOs.
- `lib/src/shop_categories.dart` — shop preview category directory DTOs, `parsePricingUuid`-style id admission and the owner-order card walk.
- `lib/src/checkout.dart` — checkout repository boundary, delivery group selection, idempotency and checkout screen.
- `lib/src/graphql_catalog_repository.dart` — storefront catalog/brands/cart GraphQL implementation and documents.
- `lib/src/graphql_checkout_repository.dart` — storefront checkout GraphQL implementation, cart/order reference assertions and typed retry advice.
- `lib/src/cart_id_store.dart` — tenant-scoped cart reference record, hydration contract, tombstone and durable/secure/file implementations.
- `lib/src/checkout_attempt_store.dart` — checkout retry proof (random key + request digest only).

## Documentation

- [Flutter plan](../../../docs/research/flutter.md)
- [Storefront contract](../../../docs/UI/storefront.md)
- [Platform docs index](../../../docs/index.md)
