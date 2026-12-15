# RusTok Catalog Mobile

Module-owned Flutter package for customer-facing catalog, product, cart and checkout surfaces.

## Responsibilities

- Render a paginated catalog through the canonical Product owner and product detail with backend-provided variant IDs. A failed next page preserves loaded products and retries the same page; a failed refresh keeps the prior snapshot. List items without a variant open product options rather than treating the product ID as a variant.
- Render cart and order summary, including add/start/update/remove cart actions, and checkout with delivery selections, customer data and retry.
- Consume host-provided `StorefrontCatalogRepository` and `StorefrontCheckoutRepository`; the package does not create GraphQL clients or own tenant/session/cart persistence.
- Keep loading, empty and error states in the package and avoid admin/operator affordances.

## Interactions

- `apps/rustok_frontend_mobile` mounts `StorefrontCatalogScreen`, `StorefrontProductScreen`, `StorefrontCartScreen` and `StorefrontCheckoutScreen`.
- The host overrides `storefrontCatalogRepositoryProvider` and `storefrontCheckoutRepositoryProvider`, and supplies cart reference and navigation callbacks. It may supply `CheckoutAttemptStore` to persist retry proof across screen restarts; without it, the package retains the key only in the current checkout screen. The optional `CheckoutAttemptRecovery` capability lets checking-out/completed carts reuse saved proof without creating a new checkout; users re-enter the original details instead of persisting contact data. `onConfirmed` may return a future; confirmation remains visible even if host or retry-proof cleanup fails, and both cleanups run independently.
- Hosts may throw `CheckoutSubmissionFailure` for explicit owner retry advice. Retryable failures pin the exact submission; non-retryable failures hide the retry action and direct users to Orders when available. Both retain proof until a confirmed order is received. Unknown failures remain ambiguous and retain the same retry identity.
- The host implementation uses shared GraphQL and canonical storefront search, product, cart and checkout surfaces.

## Entry points

- `lib/rustok_catalog_mobile.dart` — public exports.
- `lib/src/catalog_repository.dart` — catalog/cart repository boundary and Riverpod providers.
- `lib/src/catalog_screens.dart` — catalog, product and cart screens.
- `lib/src/product_summary.dart` — UI-facing product/cart DTOs.
- `lib/src/checkout.dart` — checkout repository boundary, delivery group selection, idempotency and checkout screen.

## Documentation

- [Flutter plan](../../../docs/research/flutter.md)
- [Storefront contract](../../../docs/UI/storefront.md)
- [Platform docs index](../../../docs/index.md)
