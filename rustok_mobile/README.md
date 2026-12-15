# RusTok Mobile Workspace

Flutter workspace based on `docs/research/flutter.md` and ADR `2026-11-12-mobile-admin-business-operator-boundary.md`.

## Architectural scope

- **`apps/rustok_frontend_mobile`** — customer storefront: catalog, product detail, cart, checkout, blog, search, account and customer orders.
- **`apps/rustok_admin_mobile`** — business/operator host: authenticated access and order listing/detail. System DevOps controls (module toggles, migrations and engine recovery) remain reserved for desktop/agent surfaces.

## Structure

- `packages/app_core` — shared errors, results and environment primitives.
- `packages/app_ui_kit` — design tokens and presentational widgets.
- `packages/app_graphql` — GraphQL HTTP/WebSocket transport, auth session lifecycle and refresh.
- `packages/app_route_contracts` — typed route and query contracts.
- `packages/app_module_contracts` — generated-entry contracts, surface registration and module routing types.
- `packages/rustok_catalog_mobile` — customer catalog, product, cart and checkout UI with host-provided repositories.
- `packages/rustok_blog_mobile` — published posts, detail and public comments.
- `packages/rustok_search_mobile` — search, suggestions and presets.
- `packages/rustok_order_mobile` — storefront and operator order UI through distinct repository methods.
- `packages/rustok_auth_mobile` — sign-in/account UI and tenant-scoped secure session persistence.

## Implemented now

- Host routing uses `go_router` and `ShellRoute`. Storefront mounts package-owned surfaces and renders fallback placeholders for generated entries without mobile implementations; admin mounts business orders only.
- Storefront catalog/cart and checkout use the existing server GraphQL surfaces, not Flutter-only backend APIs. The catalog uses the canonical Product list with retryable pagination; product detail distinguishes missing products, failures and empty variants. Checkout includes cart reference validation, delivery group selection and a tenant/cart-scoped idempotency key retained in secure storage across ambiguous retries. It stores only the random key and request digest; differing checkout details are blocked. Explicit GraphQL retry advice is honored without clearing proof on rejection; a checkout deep link can recover a cart only when that device has saved proof, and inactive carts can reuse it without creating a new checkout.
- Auth uses the existing GraphQL sign-in, `me`, logout and refresh operations. Both hosts wire a tenant-scoped secure session store and use a separate unauthenticated client for sign-in. The shared screen distinguishes credential rejection, rate limits and transient failures; failed local session publication retries the same still-valid session without reissuing credentials. Explicit unauthenticated probes discard only matching credentials. Confirmed sign-out is retained across local cleanup retries and never clears a replacement session; failures to confirm sign-out preserve the local session. Unconfirmed refresh offers explicit reauthentication instead of a futile retry. The shared in-memory store is still available to tests and other callers but is not the host default. Customer Orders distinguish explicit unauthenticated/permission-denied GraphQL errors from transient failures, and sign-in can return to the original order without accepting external return targets. Both order lists validate page metadata and preserve previous orders when a later page fails; detail rejects mismatched order IDs.
- The shared refresh service sends a fresh 256-bit retry key in the canonical HTTP header, uses no GraphQL cache and retries an ambiguous result at most once with the same bearer and proof (10-second budget). When a direct access JWT projects a session, refresh also sends `x-rustok-expected-session-id` and rejects a response for another tenant, user or session without retry; malformed JWT-shaped projections fail before I/O. Opaque credential-only callers omit the optional header. Explicit conflicts are not retried. The manager rejects an unchanged access bearer even if a new refresh credential is returned; direct Auth JWTs carry a fresh issuance nonce so same-second refresh cannot repeat it. Both hosts schedule a session-provider refresh at access-token expiry; authenticated bootstrap/account probes also recover an explicit HTTP 401 once with a revisioned refresh and retry the read with the recovered bearer. Queued session reads and 401 recovery recheck the current store after an older operation rather than inheriting its stale result or failure; a replacement login can read or recover independently while the old operation finishes. Mutations are not replayed by this recovery. Sign-out sends the selected session's explicit bearer even if the host repository has a different static bearer. The store owns revisioned refresh claims and conditional settlement; the secure store serializes updates within each instance. It does not coordinate separate stores or processes.
- The storefront host supports an explicit tenant ID or resolves it through `currentTenant`; Blog requires that ID for public post queries. The cart ID is tenant-scoped and persists in secure storage by default; an optional host-owned JSON file is available explicitly. Cart/checkout wait for hydration, and clearing persists a tombstone so an optional seed cannot revive the cart. Search retains results on failed pagination or same-query refresh and opens supported document suggestions; Blog retains posts on failed list refresh and keeps articles visible while comments paginate or fail.
- Both hosts' generated manifests are derived from `rustok-module.toml`; storefront uses `provides.storefront_ui`, admin uses `provides.admin_ui`.

## Regenerate mobile manifests

```bash
python3 rustok_mobile/tooling/scripts/generate_mobile_manifest.py --repo-root . --surface storefront
python3 rustok_mobile/tooling/scripts/generate_mobile_manifest.py --repo-root . --surface admin --output rustok_mobile/apps/rustok_admin_mobile/lib/registry/mobile_manifest.g.dart --snapshot-output rustok_mobile/tooling/snapshots/mobile_manifest.snapshot.json
```

## Resolve and verify

Run Flutter dependency resolution from the workspace root; Pub writes the shared package configuration and lockfile there. Each listed member declares `resolution: workspace`. Legacy per-package lockfiles are not the workspace source of truth; in particular, the existing host locks do not yet include `flutter_secure_storage` transitives. Run Pub with a Flutter SDK before treating dependency resolution as verified.

```bash
cd rustok_mobile && flutter pub get
```

From the repository root:

```bash
python3 rustok_mobile/tooling/scripts/check_mobile_codegen.py --repo-root . --surface storefront
python3 rustok_mobile/tooling/scripts/check_mobile_codegen.py --repo-root . --surface admin --manifest rustok_mobile/apps/rustok_admin_mobile/lib/registry/mobile_manifest.g.dart --snapshot rustok_mobile/tooling/snapshots/mobile_manifest.snapshot.json
python3 rustok_mobile/tooling/scripts/verify_storefront_graphql_contract.py --repo-root .
python3 -m pytest -q rustok_mobile/tooling/tests
```

The GraphQL verifier is source-backed; live server execution is separately opt-in. Flutter widget and package tests require a Flutter SDK (`flutter test` from each host/package).
