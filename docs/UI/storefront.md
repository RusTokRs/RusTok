---
id: doc://docs/UI/storefront.md
kind: project_overview
language: markdown
last_verified_snapshot: snap_jsonl_00000021
source_language: markdown
status: verified
---
# Storefront: Host and Contract

RusToK supports two web storefront host applications and a separate mobile storefront host:

- `apps/storefront` — primary Leptos SSR-first host;
- `apps/next-frontend` — parallel Next.js host;
- `rustok_mobile/apps/rustok_frontend_mobile` — Flutter customer storefront mobile host.

All implementations must maintain a unified backend, routing, locale, and module contract. Leptos storefront remains the primary Rust SSR/hydrate host path, Next.js storefront is the headless parallel, and Flutter storefront mobile is the mobile/headless host without Flutter-only backend API.

## Host Contract

- Host renders the shell and generic module pages.
- Module-owned storefront packages are connected via manifest-driven wiring.
- Checkout module surfaces are mounted via platform-known slots `checkout_shipping_handoff`, `checkout_payment_handoff` and `checkout_result_handoff`; slots do not transfer ownership of business logic to the host application.
- Generic storefront routes live in the `/modules/{route_segment}` family with a locale-aware variant where required by the host runtime.
- Module-owned packages must build internal links via the host route context, not via hardcoded route strings.
- For Leptos storefront packages, query/state reads must also go through the shared helper layer
  `leptos-ui-routing`; the storefront does not create a second package-local route helper on top of `UiRouteContext`.

## Data-Layer Contract

- For Leptos storefront, the default path in production runtime is: `UI -> local API -> #[server] -> service layer`.
- The server mounts the SSR routes, in full or `storefront_ssr` mode. It
  supplies tenant and service context. The storefront neither initializes the
  database nor selects an event delivery transport.
- The external GraphQL contract `/api/graphql` remains mandatory and is a supported parallel path.
- The host selects native `#[server]` or GraphQL by build/runtime profile; it does not automatically switch from native execution to GraphQL after a native error.
- New module-owned storefront UI should not be designed as GraphQL-only if it can work via `#[server]`.
- Standalone CSR for a Leptos storefront package is considered a debug/compatibility profile: such a package must have a GraphQL/REST fallback and must not require `/api/fn/*`.
- Module-owned storefront packages must not collapse typed business snapshots into summary-only UI state:
  if the backend already returns typed adjustments, delivery ownership, or other language-agnostic business keys,
  the package API and UI must preserve these fields, not discard `scope`/metadata at the last mile.

## Canonical Routing and Locale

- Canonical URL policy and alias storage live in the backend/domain layer, not in the storefront host.
- Channels owns the Shop landing's locale-to-segment configuration for each
  Web target and its channel defaults. Commerce's public
  `storefrontShopRoutes` projection uses those settings for the resolved channel. The
  host matches only an exact admitted locale and owner-issued segment, or the
  built-in `shop` entry as a temporary redirect to the current mapping. This
  does not install a wildcard page or change catalog, checkout or site-home URLs.
- The same Web profile carries optional per-language index addresses for Blog
  and Forum. Pages → Homepages → Web URLs shows a section only when its module
  is admitted for the channel. An empty override inherits from the channel;
  explicitly entering `blog` or `forum` restores that section's native index on
  the target. The owner rejects overlapping shop, blog, and forum addresses
  for the same language and Web target, including conflicting inherited values.
  Pages projects the exact admitted aliases through `storefrontHomepageWebRoutes`
  for Next.js and the native Pages storefront adapter for Leptos. Hosts only
  mount the module-owned index behind an exact matching alias; index changes
  do not move posts, feeds, topics, or categories. No alias is registered for a
  mobile delivery target or a disabled section.
- The storefront uses a backend preflight for canonical route resolution before rendering a page.
- Effective locale is selected by the runtime/host layer once and then passed through to the UI surface. A malformed explicit locale path selector is a missing route, not a request to render Home or a module in the fallback locale; valid locale preferences remain subject to tenant site-locale admission.
- Manifest-entry adapters use `UiRouteContext.locale` and module-owned locale bundles from `[provides.storefront_ui.i18n]`; hardcoded copy is acceptable only as the last fallback for a missing key.
- Query-based locale fallback is allowed only as a backward-compatible path; module-owned UI must not introduce its own fallback chain.
- Route/query parity between `apps/storefront`, `apps/next-frontend` and `rustok_frontend_mobile` must be maintained at the level of
  key semantics and host contract, even if specific helper implementations differ.

### Built-in Shop landing

The Shop entry remains separate from the site home and the full Product catalog.
A published Page Builder assignment for the current channel, Web target and
language takes precedence over built-in merchandising. Without an assignment,
the Shop landing uses Product's public catalog to show up to eight top-level
category cards and eight recently published products. Each category card links
to its root and up to three immediate subcategories from the same admitted
directory, without an extra catalog read. The Shop-only read can resolve
Taxonomy's assigned image via the Media public-image provider for each shown
root. Missing or denied images leave the existing category icon. These links open the existing
category-filtered catalog, whose results include descendants; product links
keep their existing detail routes. A nonempty New arrivals preview adds a
direct link to the full catalog, newest publication first. The catalog action
and language switching remain available independently of the landing content.
The Shop search sends only the Product catalog's `search` query with a normal
GET form, using the active storefront URL locale policy. It works without
hydration and above built-in and published layouts.

Both storefronts reuse the Product-owned card presentation and request-scoped
catalog admission. They do not synthesize promotions, prices, stock or products.
An unavailable publication or catalog read is distinct from a successful empty
response.

Use **Product Showcase** or the Page Builder Commerce palette for a composed
Shop homepage. The palette offers separate **Categories** and **New arrivals**
blocks plus the original combined **Live catalog**. Commerce and Product must
be enabled; the browser-intent endpoint verifies module availability before an
insert or drop. Published artifacts carry only inert, versioned slots, not
a copy of prices, stock, or product records. The classic Page Builder inspector
sets a New arrivals block to 4, 8, or 12 cards, with 8 as the default. Save and
publish the page to apply the count; the combined block always keeps 8.

After reviewed publication and assignment to Shop, each dedicated slot mounts
its current Product projection for the admitted channel, Web target and
locale. Only the first usable slot of each kind mounts. If either dedicated slot
is present, the combined block is skipped to avoid duplication; older layouts
with just a combined block continue to show both parts. Other section routes
are unchanged. The catalog link works even if JavaScript is unavailable; inline
placement uses the storefront bridge. The editor canvas does not fetch live
buyer data.

### Built-in section navigation

Generated storefront navigation points to the effective Shop, Blog and Forum
indexes for the active channel, delivery target and language. Short shopper URLs
are a presentation choice; a built-in link does not depend on the legacy index
redirect. Authored Navigation menu links and published Page Builder content stay
under their respective owners and are not rewritten on read. The shared authored
`/modules/blog` entry works on both storefront hosts: Next admits the Blog index
for the locale/channel and redirects to its canonical `/blog` or configured
section segment, preserving the query. Catalog and detail paths remain separate
from section index links.

The storefront uses `storefrontEnabledModules` in GraphQL and the equivalent
native Leptos projection. Both intersect the tenant's effective module policy
with the resolved channel's disabled bindings. A channel can hide a section but
cannot activate a module unavailable to the tenant. The platform-wide
`enabledModules` query is unchanged.

### Next.js on multiple Web domains

An installation may use one Next.js process and backend for multiple Web
targets in the same tenant. Set `RUSTOK_STOREFRONT_WEB_HOSTS` to a comma-separated
list of exact public DNS names (no scheme, port or wildcard),
`NEXT_PUBLIC_TENANT_SLUG` to the installation's tenant, and `RUSTOK_API_URL` to
the fixed backend origin. Keep an active Channels Web Domain target for every
listed domain. The ingress must preserve the public `Host` to Next.js, and the
backend's existing request-trust configuration must trust only the actual
Next.js or last-hop reverse-proxy addresses (`forwarded_headers_mode: trusted_only`
and narrow `trusted_proxy_cidrs`). The ingress is not a second owner of channel
settings; the list only admits requests to the Next deployment.

Next forwards the admitted host on server-side and browser GraphQL calls,
the public locale policy, and SEO page-context lookups. Relative storefront
metadata links are based on the admitted domain's public HTTPS origin. It does not relay
browser-provided tenant, channel or forwarding selectors through its GraphQL
bridge. The backend rejects an untrusted or unmatched required Web host with
HTTP 421 instead of silently using a primary/default channel. Leave
`RUSTOK_STOREFRONT_WEB_HOSTS` unset to keep the existing single-site deployment
behavior. Native Leptos already uses the same backend host discovery rule and
does not need the Next.js deployment settings.

The same Web list is the production Next Fluent allow-list. For a single-site
process without Web bindings, set `RUSTOK_STOREFRONT_TRUSTED_HOSTS` to exact
host names (an optional port is allowed) or set the existing
`NEXT_PUBLIC_SITE_URL` / `NEXT_PUBLIC_STOREFRONT_URL` to the canonical public URL.
List an additional proxy-facing authority explicitly if that is the Host received
by Next. Neither the request nor the default SEO localhost placeholder is used
to choose trusted hosts. The build does not need deployment host settings; a
production process with no valid list responds with 503, and a request from
outside a configured list receives 421 before locale redirects.

### Optional short storefront URLs

The site's Modules → Channels setting `hide_storefront_locale_prefix` supplies
the fallback. In Pages → Homepages → Web URLs, each Web target may inherit or
override the channel's own choice to turn on shopper-facing short addresses. With the setting off, existing
prefixed routing remains unchanged. The storefront can keep a visitor's chosen
language in its own first-party preference cookie, separate from admin language.
This does not alter product, page, Shop or Forum route identities.

Explicit, language-qualified URLs remain available independent of the cookie.
Use those stable language variants in canonical language references and
`hreflang` where the owner exposes translations. Cookie-dependent storefront
documents must not be cached publicly or treated as the independent URLs of
each translation. See [Google Search Central](https://developers.google.com/search/docs/specialty/international/managing-multi-regional-sites).

## Parity with Next.js and Flutter Storefront

- `apps/next-frontend` must maintain parity with `apps/storefront` in route, auth, i18n, and backend contracts.
- `rustok_frontend_mobile` must use the same customer-facing storefront contract and not mix with admin/operator mobile UX.
- Flutter catalog/cart surfaces live in `rustok_mobile/packages/rustok_catalog_mobile` and are mounted by the host via the repository boundary; read/write cart actions go through the canonical storefront GraphQL surface in the host-owned repository, the cart id is stored only in the host-owned cart id store, and the package does not create its own GraphQL client, tenant resolver, locale fallback chain, or cart storage contract.
- Next.js and Flutter storefront must not duplicate storage or canonical-routing logic in the frontend layer.
- The source of truth for transport and canonical routing remains on the backend side.

## Verification

- `npm.cmd run verify:storefront:routes`
- targeted storefront contract and smoke checks for affected module-owned surfaces
- cross-reference with the [manifest-layer contract](../modules/manifest.md) when UI wiring changes

## Related Documents

- [Leptos storefront docs](../../apps/storefront/docs/README.md)
- [Next.js storefront docs](../../apps/next-frontend/docs/README.md)
- [Flutter storefront mobile docs](../../rustok_mobile/apps/rustok_frontend_mobile/README.md)
- [Flutter package catalog/cart](../../rustok_mobile/packages/rustok_catalog_mobile/README.md)
- [Manifest-Layer Contracts](../modules/manifest.md)
- [ADR: SSR-first Leptos hosts with headless parity](../../DECISIONS/2026-04-24-ssr-first-leptos-hosts-with-headless-parity.md)
- [UI index](./README.md)
- [Documentation Map](../index.md)
