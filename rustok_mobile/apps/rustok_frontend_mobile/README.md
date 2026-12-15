# RusTok Frontend Mobile

Flutter storefront mobile host for customer-facing RusTok experiences. It is separate from `rustok_admin_mobile` so operator and customer UX do not drift into one host.

## Responsibilities

- Own tenant, locale, authentication/session and GraphQL context; consume the existing server GraphQL API without a Flutter-only backend.
- Mount catalog, product detail, cart and checkout from `rustok_catalog_mobile` at `/products`, `/products/:slug`, `/cart` and `/checkout` (`/catalog` redirects to `/products`). The catalog uses the canonical Product page and retryable pagination; the detail distinguishes missing products, failures and empty variants.
- Mount Blog at `/blog`, Search at `/search`, customer Orders at `/orders` and Account at `/account` (`/profile` redirects to `/account`; `/account/orders` aliases `/orders`). Guest order access offers sign-in and preserves the requested list or order through a same-host return target. Explicit permission denial and transient failures have separate UI; an authenticated account is never automatically redirected back in a loop. Account uses the shared sign-in flow and a public sign-in client; an explicit unauthenticated current-user response discards only matching credentials and returns to sign-in, while transient account-detail failures preserve the session and offer retry. HTTP 401 on the authenticated account probe forces one revisioned refresh and retries the read with the recovered bearer; the host also schedules refresh at access-token expiry. Confirmed logout retries only local cleanup if storage fails and preserves a replacement session/cart; unconfirmed refresh offers explicit reauthentication.
- Resolve generated storefront module routes under `/modules/:routeSegment`, with package mounts for known surfaces and fallback placeholders for the rest. Search opens supported document suggestions and accepts only unambiguous root-relative result links; Blog canonical links are validated before navigation.
- Persist the current cart ID in tenant-scoped secure storage by default; cart and checkout wait for hydration before deciding that no cart exists. Explicit cart creation reuses a persisted cart if it still exists; concurrent creation is single-flight. The optional file adapter remains available for explicit file-backed setups and tests.
- Validate checkout cart references and preserve a checkout attempt key across ambiguous retries and screen restarts. The secure, tenant/cart-scoped entry stores only the random key and a SHA-256 request digest; differing checkout details are blocked. Explicit GraphQL retry advice is honored: retryable failures pin the same submission, while explicit rejections offer Orders instead of a futile retry; neither clears proof. A deep link can recover a cart only when this device has saved proof; checking-out/completed carts can reuse that proof without creating a new checkout, and a later deep-link visit rechecks proof after confirmation. Search maps canonical Rust `/store/products/{id}` and `/modules/blog?slug=...` URLs to the mobile routes.

## Entry points

- `lib/main.dart` — app bootstrap and provider wiring.
- `lib/app_shell/storefront_shell_page.dart` — mobile shell and navigation.
- `lib/app_shell/storefront_context.dart` — runtime context, tenant ID resolution, secure auth session, GraphQL wiring and tenant-scoped cart ID store.
- `lib/data/storefront_catalog_repository.dart` — catalog, product and cart GraphQL adapter.
- `lib/data/storefront_checkout_repository.dart` — checkout cart, delivery selection and completion GraphQL adapter.
- `lib/data/storefront_checkout_attempt_store.dart` — secure, tenant/cart-scoped retry proof; stores a random key and request digest, never raw checkout data.
- `lib/routes/storefront_router.dart` — route table, search URL mapping and host checkout wiring.
- `lib/registry/storefront_mobile_manifest.g.dart` — generated storefront registry.
- `lib/registry/storefront_surface_registry.dart` — maps generated entries to mounted mobile packages.
- `../../tooling/scripts/verify_storefront_graphql_contract.py` — source-backed catalog/cart GraphQL verifier; `../../tooling/tests/test_mobile_module_graphql_contract.py` covers additional module operations.

## Runtime defines

- `RUSTOK_STOREFRONT_SERVER_BASE_URL` — backend base URL; default `http://localhost:8080` for a local run, override for device/preview deployments.
- `RUSTOK_STOREFRONT_TENANT_SLUG` — tenant slug used by GraphQL headers; defaults to `default`.
- `RUSTOK_STOREFRONT_TENANT_ID` — optional tenant UUID; if omitted, `currentTenant` resolves and validates it against the configured slug.
- `RUSTOK_STOREFRONT_LOCALE` — effective locale; defaults to `en`.
- `RUSTOK_STOREFRONT_CART_ID` — optional initial cart UUID, scoped to the configured tenant; used only when secure storage has no entry. A saved ID wins, and an explicit clear persists a tombstone so a configured seed cannot revive it.
- `RUSTOK_STOREFRONT_CART_ID_FILE` — optional JSON file used by the explicit file-backed cart ID adapter; without it the host uses secure storage by default (no file or link configuration needed).
- `RUSTOK_STOREFRONT_CART_STORAGE_KEY` — optional base key for cart persistence; defaults to `rustok.storefront.cart_id`, with tenant slug appended.

## Documentation

- [Flutter plan](../../../docs/research/flutter.md)
- [Storefront contract](../../../docs/UI/storefront.md)
- [Platform docs index](../../../docs/index.md)
