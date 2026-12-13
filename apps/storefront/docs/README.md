# Leptos Storefront Documentation

> **MANDATORY FOR AI AGENTS — Read these guides BEFORE any code changes:**
>
> **Module UI Package Guides (for `crates/modules/rustok-*/storefront` packages):**
> - [Architecture Guide](../../../docs/UI/module-package-architecture.md) — explains **FFA** (Fluid Frontend Architecture), `core/transport/ui` split, dual-path model
> - [Implementation Guide](../../../docs/UI/module-package-implementation.md) — **internal libraries** (`leptos-ui`, `leptos-ui-routing`, `rustok-graphql`, etc.), **i18n rules**, file structure, forbidden patterns
> - [Verification Guide](../../../docs/UI/module-package-verification.md) — verification commands, common errors
>
> **FSD Architecture:** This host follows **Feature-Sliced Design** layers: `app`, `widgets`, `features`, `shared`. Module storefront UI must NOT be placed in `apps/storefront/src/` — it belongs in owner module packages.
>
> **IMPORTANT RULES:**
> - **DO NOT write custom UI components** — check [Rust UI Component Catalog](../../../docs/UI/rust-ui-component-catalog.md) first
> - **DO NOT invent custom i18n** — use `rustok-ui-i18n` for module UI packages (see Implementation Guide)
> - **DO NOT remove GraphQL** when adding `#[server]` — both must coexist
> - **DO NOT write Leptos code in `core.rs`** — CI will reject it

Local documentation for `apps/storefront` as the Leptos SSR-host storefront application.

## Purpose

`apps/storefront` is the Rust-first SSR-first storefront host for RusToK. The application renders shell, home page, generic module pages, and mounts module-owned storefront UI through manifest-driven wiring.

FFA classification: `apps/storefront` is an `FFA-compatible composition host`, not a module-owned UI package. Its FFA responsibility is to maintain storefront shell/routing/context composition and not move module-specific storefront workflows from owner packages into the host.

The responsive header renders registered navigation contributions once, in a
native checkbox-controlled panel below the desktop breakpoint. Fallback links
use the same panel; search and owner action controls wrap independently.
No new navigation binding or authorization policy is inferred by the host.
Browser and CSS build verification remain pending.

The first host-level FFA slice has already been applied to the storefront header: route/link policy lives in
`src/widgets/header/core.rs` without Leptos dependencies, while `header/mod.rs` remains the Leptos
render adapter. This split is enforced by the fast verifier `npm run verify:frontend:host-ffa-contract`.
Header search uses the registered localized `/modules/search` route and a native GET form, including
without a full-page WASM runtime. Only tenant-enabled source scopes are offered; the default falls
back to all sources when its module is unavailable. Search still enforces its own audience policy.

Host-shell copy is resolved from Fluent catalogs by `rustok-ui-i18n` using the
effective locale already supplied by the runtime. The storefront host has no framework-owned i18n
catalog generator or package-local locale fallback chain.

Host context server functions are split by concern: enabled-module, canonical-route and SEO page-context
adapters live next to their context contracts. Module-specific canonical mounts may call a module-owned
route facade and perform only HTTP composition in the host.

## Responsibility boundaries

- own the Leptos storefront host and its SSR/runtime wiring;
- mount module-owned storefront packages from `crates/modules/rustok-*/storefront`;
- maintain the generic route contract for storefront modules;
- mount owner-admitted canonical route families without reading module persistence or historical ledgers;
- pass `UiRouteContext` and effective locale to module-owned packages;
- not pull module business UI and module transport contracts into the host.

## Runtime contract

GraphQL endpoint selection is shared with module UI adapters via
[`rustok-graphql`](../../../crates/ui/rustok-graphql/README.md); the host does
not implement a separate environment or URL normalization policy.

- GraphQL transport is not removed and remains a mandatory external contract.
- Native Leptos `#[server]` functions are used as the preferred internal data-layer path in the SSR/hydrate runtime in parallel with GraphQL.
- CSR/WASM for Leptos storefront packages is a compatibility/debug profile. If a package must run standalone, it must have a GraphQL/REST fallback and not require `/api/fn/*`.
- The home shell renders only host introduction and registered owner slots. No synthetic
  products, prices, ratings, service telemetry or unwired newsletter controls are presented
  as live data. Catalog links are available only when the registered Product page is enabled.
- Standalone CSR admits query selectors through the same bounded single-value decoder as SSR.
  Invalid or duplicate selectors render a localized error before Auth or module initialization.
  CSR matches only home, generic module, and Messages document route shapes, with or without
  a locale prefix. The normalized path locale takes precedence over the `lang` query preference.
  Unsupported routes (including owner-specific canonical SSR routes) render the localized
  not-found view instead of silently mounting Home or a different module; CSR cannot set HTTP 404.
- A changed enabled-module set remounts the provider's host composition so static page and
  slot selections cannot retain the previous policy. Identical sets do not invalidate the memo.
- Generic storefront routes live under the `/modules/{route_segment}` and `/{locale}/modules/{route_segment}` families.
- Optional Forum reaction composition awaits the Forum-owned engagement mode inside the selected subject's SSR resource. It does not read tenant settings directly or request policy/revisions for unselected subjects; failed policy reads omit only the optional reaction control.
- The localized Forum topic route lives at `/{locale}/forum/t/{short_id}/{slug}` and delegates admission to `rustok-forum-storefront` before SSR. The host checks the canonical descriptor against the package's topic href builder (16 hexadecimal characters derived from the topic UUID), and preserves the encoded `reply` anchor on private no-store redirects without forwarding unrelated selectors.
- The host selects the transport path by build/runtime profile: native `#[server]` for SSR/hydrate and GraphQL for headless/CSR.
- Host routing contexts keep their native adapters separate: enabled-module resolution,
  canonical-route resolution and SEO page-context resolution live in their respective
  `shared/context/*_native_server_adapter.rs` files. The context modules select the
  native or GraphQL path and do not share an aggregate adapter.
- The enabled-module GraphQL adapter rejects missing tenant scope, blank slugs and lists
  at the 100-entry server cap rather than accepting a potentially truncated projection.
  The native reader resolves the owner policy directly and is not capped there. Shell and
  generic module-page SSR return a localized, non-cacheable 503 when that read fails, without
  an empty module bootstrap; a normal link retries the current URL. Canonical Pages rendering
  exits before generating an ETag on this failure. Public string-rendering helpers return the
  error document but cannot carry an HTTP status. Standalone CSR does not trust a module-list
  DOM bootstrap without a tenant binding: it defers composition until it reads the configured
  tenant policy (including an authoritative empty result). The host invalidates any old DOM
  module projection before reading; after success it updates or creates a unique projection
  for independent client islands. Duplicate projection tags fail closed. It shows the same reload
  affordance on failure. The existing `rustok_debug_modules=true` override remains debug-build-only
  and is not owner-issued policy.
- Standalone WASM is configured for one tenant at build time, taking the first nonempty value of
  `RUSTOK_TENANT_SLUG`, `NEXT_PUBLIC_TENANT_SLUG`, or `NEXT_PUBLIC_DEFAULT_TENANT_SLUG`. Rebuild
  when that tenant changes. These values are public routing hints, never credentials or authority;
  the server still resolves and authorizes tenant scope. Missing, overlong or embedded-control
  configuration fails closed before mounting auth; other invalid slugs are rejected by the server.
  A foreign browser auth tenant is not replaced. Native SEO and canonical-route reads use the
  middleware-resolved `TenantContext`, just like the module policy; they do not accept a tenant
  slug argument or select a tenant from the process environment. Missing request tenant context
  fails the native read. The CSR GraphQL adapters still require the configured tenant routing hint.
  Actual WASM build, GraphQL tenant routing, auth mismatch, SSR, hydration and browser retry
  require verification, including cross-tenant SEO and redirect isolation.
- Generated search mount uses host-owned `SearchStorefrontComposition`: the adapter checks tenant enablement of the `product` module, passes `UiRouteContext.locale` to a public-safe product metadata helper, and maps owner DTO to search props without moving product/search domain logic into the host. It awaits the SSR-capable resource before mounting Search; optional metadata failures remain visible without disabling manual filters. Search forms and suggestions use native navigation in scriptless SSR.
- Module-owned storefront packages must build generic module links through `UiRouteContext::module_route_base()`. Owner-specific canonical route families may be emitted by the owner module package when the route contract requires a different path.
- Module-owned storefront packages do not define their own locale negotiation policy; the effective locale comes from the host/runtime contract.
- Module-owned Leptos storefront packages read query/state through the common helper layer `leptos-ui-routing`,
  not through package-local direct access to `UiRouteContext.query_value(...)`.

## Module-owned storefront surfaces

This contract is currently used for at least:

- `rustok-pages-storefront`
- `rustok-blog-storefront`
- `rustok-cart-storefront`
- `rustok-commerce-storefront`
- `rustok-fulfillment-storefront`
- `rustok-order-storefront`
- `rustok-payment-storefront`
- `rustok-pricing-storefront`
- `rustok-product-storefront`
- `rustok-region-storefront`
- `rustok-forum-storefront`
- `rustok-search-storefront`

Build-time wiring is generated from `modules.toml` and `rustok-module.toml` through `apps/storefront/build.rs`.
Checkout composition uses separate platform-known slots `checkout_shipping_handoff`,
`checkout_payment_handoff` and `checkout_result_handoff`; the host passes the effective locale through
`UiRouteContext`, while module packages resolve strings from their own manifest-declared directories.

## Data access

Direct storefront server functions currently cover:

- `list-enabled-modules`
- `resolve-canonical-route`
- `storefront/seo-page-context`
- `pages/storefront-data`
- `blog/storefront-data`
- `cart/storefront-data`
- `cart/decrement-line-item`
- `cart/remove-line-item`
- `commerce/storefront-data`
- `commerce/create-payment-collection`
- `commerce/complete-checkout`
- `pricing/storefront-data`
- `pricing/storefront-data` can now also show an effective pricing preview,
  if the storefront route carries optional query context (`currency`, `region_id`, `price_list_id`, `quantity`),
  and exposes a pricing-owned selector of active price lists over this context;
- `product/storefront-data`
- `region/storefront-data`
- `forum/storefront-data`
- `forum/storefront-topic-route`
- `forum/storefront-topic-create`
- `forum/storefront-reply-create`
- `search/storefront-search`
- `search/storefront-filter-presets`
- `search/storefront-suggestions`
- `search/storefront-track-click`

The GraphQL path remains a working and supported headless contract for module-owned storefront surfaces. Forum route resolution uses the additive `forumStorefrontTopicRoute` query and the same exact audience owner as the native path. `cart/storefront-data` now serves the cart-owned cart workspace with a seller-aware delivery-group snapshot, `cart/decrement-line-item` and `cart/remove-line-item` provide a safe line-item write-side within the cart boundary, and `commerce/storefront-data`, `commerce/select-shipping-option`, `commerce/create-payment-collection`, and `commerce/complete-checkout` serve the aggregate checkout workspace in `rustok-commerce/storefront`, maintaining the seller-aware shipping selection contract end-to-end.

## Canonical routing and locale

- Canonical and alias state is stored in backend/domain layers, not in the storefront host.
- Storefront admits the enabled-module projection before owner route or SEO preflight.
  Disabled pages return the same localized private noindex 404 as unregistered pages.
  Unregistered source URLs may still receive an explicit SEO-owned redirect.
  If the alias reader fails for an unregistered source, return private/no-store 503
  instead of a false 404; only a successful read without a redirect confirms absence.
  Pages and canonical Forum routes reuse the admitted module projection for rendering;
  policy-read failures return 503 before route resolution.
  A failed SEO read on a registered page renders without SEO metadata or redirect;
  the content-only canonical resolver is not a public redirect fallback because it
  lacks the request channel and SEO provider visibility admission.
- All host document redirects, including SEO 301/302/307/308 and owner canonical redirects, are
  private/no-store: their decisions depend on the current tenant, channel, locale and owner
  state. Invalid redirect status or HTTP Location values return private 503.
  Generic shell/module HTML is also private/no-store, even without a CSP nonce.
  Only the existing canonical Pages composition contract allows private revalidation
  for eligible anonymous nonce-free documents. Static resources are unaffected.
- Forum topic route admission is separate from SEO composition: `rustok-forum-storefront` returns only visibility-admitted `CANONICAL` or `REDIRECT` DTOs, and the host applies private `308`, `404` or `503` responses before rendering.
- Forum `GONE` remains hidden and collapses to the same public `404` as missing or non-visible content until an owner-approved visibility snapshot exists.
- Consume policy is build-profile-selected: Leptos monolith/hydrate uses native `#[server]`, headless/CSR uses GraphQL, and transport errors do not automatically switch from native execution to GraphQL.
- `SeoPageContext` is split into `route` and `document`: the route part handles redirect/canonical/hreflang, the document part handles typed SSR head metadata.
- `SeoPageContext.document.structured_data_blocks` contains typed JSON-LD blocks (`schema_kind`, `schema_type`, `source`, payload), not host-local raw schema mapping.
- `storefront/seo-page-context` on SSR now also passes the host `RequestContext.channel_slug` to `rustok-seo`, so channel-restricted forum topics receive SEO head only in the matching public channel.
- Rust-side head serialization is extracted to `rustok-seo-render`, so the host does not maintain its own second renderer over the same SEO contract.
- Locale-prefixed routes are the primary route contract. A malformed locale path
  selector (or reserved host route segment) returns a localized private noindex
  404 before owner route resolution. Valid locale tags still pass through the
  tenant site-locale policy, including its existing fallback for disabled locales.
- Host locale normalization goes through the shared `rustok_api::normalize_locale_tag`, not through package-local rules.
- Legacy query-based locale fallback is only allowed as a backward-compatible generic module path.

## SEO parity evidence

- Leptos Storefront is the Rust-host reference for SSR SEO rendering: it consumes `SeoPageContext` through `storefront/seo-page-context` and serializes the head via `rustok-seo-render`.
- FORUM-24I does not claim Forum canonical, hreflang or structured-data integration for the new topic path; that remains a separate owner/SEO composition slice.
- D8/D9 compile-free evidence is seeded in the Next storefront fixture so route ownership and long-tail differences stay explicit across Rust and Next hosts.
- Final closeout still requires live SSR smoke evidence for runtime page context, robots/canonical/hreflang metadata and structured-data blocks against a running backend.

## Interactions

- `apps/server` provides GraphQL and Leptos server-function surfaces.
- `crates/modules/rustok-*` publish module-owned storefront packages and runtime transport contracts.
- `apps/next-frontend` is a parallel storefront host and must maintain parity at the contract level, not at the literal code structure level.
- `leptos-ui-routing` serves as the common Leptos route/query plumbing for both admin and storefront;
  the storefront host must not duplicate this layer with a separate Rust helper crate.

## Verification

- `npm.cmd run verify:storefront:routes`
- `node scripts/verify/verify-forum-topic-route-storefront-mount.mjs`
- storefront-specific targeted smoke/contract runs on module-owned surfaces
- when changing manifest wiring, cross-reference with `docs/modules/manifest.md`

## Related documents

- [Implementation plan](./implementation-plan.md)
- [Forum storefront documentation](../../../crates/modules/rustok-forum/storefront/README.md)
- [Storefront architecture notes](../../../docs/UI/storefront.md)
- [Manifest layer contract](../../../docs/modules/manifest.md)
- [ADR: SSR-first Leptos hosts with headless parity](../../../DECISIONS/2026-04-24-ssr-first-leptos-hosts-with-headless-parity.md)
- [Documentation map](../../../docs/index.md)

## Product buyer mounting (2026-10-30)

SSR middleware copies the already-resolved `TenantContextExtension`, request parts and runtime
into a request Leptos Owner. Tenant resolution is an outer middleware in the server composition;
child render Owners inherit it through scoped futures. Native SSR auth remains Axum request
metadata, not a browser-auth snapshot fabricated by the host.

The SSR document selects Blog and buyer bootstrap scripts using both the
admitted enabled-module snapshot and the rendered mount markers. The generic
Cart host anchor alone does not load Commerce on Blog-only pages: Cart requires
both Cart and Commerce, while a real enabled Product buyer mount still needs
its quote controller even if Cart writes are disabled. Error and not-found
documents have no admitted island policy. Both scripts also require their
existing build features and a CSP nonce. This is host composition, not
authorization. When both asset features and both actual mounts are present,
the host selects one combined WASM instance instead of two bootstraps.
Build all three artifacts for a server with both asset features:
`node apps/storefront/scripts/build-blog-comment-client.mjs`,
`node apps/storefront/scripts/build-product-buyer-client.mjs`, and
`node apps/storefront/scripts/build-combined-islands-client.mjs`.
The combined artifact is required at server build time; single-feature
deployments do not build it. The shared Leptos Owner owns the canonical
AuthContext and outlives both independently mounted roots. Navigation retires
both consumers before disposing the Auth owner. No JS credential bridge is used.
Combined compilation and mounted browser verification are still pending.

The public Product snapshot includes only resolved tenant slug, catalog and route state. One
browser AuthProvider and Cart controller are mounted by the host; the Product owner receives that
controller rather than creating a separate Cart session. The provider binds a missing canonical
public tenant before refresh and refuses foreign stored scope. No bearer or guest capability is
serialized. The host projects enabled modules and synchronously fences same-document history
changes; client policy is not server authorization. Pagehide permanently retires the
mounted buyer context; a persisted pageshow (BFCache restoration) invalidates the
context and reloads the document before another client operation can start. Build the client with
`node apps/storefront/scripts/build-product-buyer-client.mjs` and explicitly enable
`product-buyer-assets`; generated target assets are not tracked. Without a client, SSR controls
remain disabled with an explicit notice. The navigation guard and late-landing handshake have
bounded browser tests, but the actual build, cookie/Set-Cookie propagation, Owner inheritance,
mounted WASM and real-service behavior are **not runtime-proven** by those tests.

## SSR Auth composition (source only)

The document router (home, localized home, modules, Forum and messages)
uses Auth UI's shared SSR exchange only for actual document navigation.
The middleware requires a trusted `TenantContextExtension`, matches the
cookie's slug, forwards the independently resolved tenant UUID, and checks
the owner response's direct JWT tenant/subject projection. It does not turn
a cookie into a tenant selector or manufacture a native server principal.
Both shell and module render Owners mount `AuthProvider` with the request
snapshot; public asset/feed routes do not consume refresh credentials.
The Blog discussion island mounts from its unique SSR marker, not from the
retired LocalStorage access-token entry. The shell supplies its public request
tenant through a unique host attribute; the WASM entry validates containment
and binds that tenant to AuthProvider before session restoration. A foreign
stored tenant is refused by Auth UI. Guest visitors can mount the discussion,
but the Comments composer remains authenticated-only and the backend checks
every mutation. Replaced mount points or a changed URL during async asset
loading are rejected; missing or invalid payloads leave the SSR list intact.
Concurrent bootstrap calls share a single pending mount. Pagehide and external
navigation retire the Blog owner, dispose its subscriptions and prevent late
asset completion from remounting it; BFCache restore requests a fresh document.
These are source-level changes with unrun bootstrap regressions, not mounted
browser evidence. Blog-only and buyer-only documents retain their independent
WASM artifacts; combined documents use the shared owner described above.
Mounted cookie restore, simultaneous Auth providers and browser write/reload
verification are still required.
The bounded, single-value query admission middleware runs before document Auth,
so rejected selectors return private HTTP 400 without exchanging a refresh cookie.
The document renderer escapes the locale attribute at the HTML boundary.
Credential-bearing or non-navigation documents are private/no-store, cannot
revalidate via conditional headers, and vary by Cookie/Authorization.
A successful exchange relays its rotated sensitive cookie unless an explicit
handler owns that cookie. Rejection does not clear it.
When embedded in apps/server, the final host response policy requires Secure
for all Set-Cookie fields in production or with trusted HTTPS proxy evidence,
including a rotated or cleared refresh cookie. It never removes an explicit
Secure attribute.

The SSR routes and native server functions are mounted by `apps/server`
(either the full host or its `storefront_ssr` mode). This gives them the
same tenant resolver, owner services, module policy, and transaction
capabilities as the rest of the server. The storefront package does not
open the database or resolve an Events publisher at startup. Its separate
binary is for browser-only CSR development against the server's APIs.

### Storefront registry admission

The host build rejects missing local package manifests, mismatched module slugs,
missing selected surface Cargo dependencies, simultaneous surface/support declarations,
invalid or duplicate route segments and duplicate component IDs. The reserved host component and Pages authoring route cannot be claimed by generated surfaces.
Runtime registry registration rejects duplicate ownership rather than selecting the
first registered route. Installed build selection and tenant availability remain
separate; this does not convert hardwired packages to removable Cargo features.
