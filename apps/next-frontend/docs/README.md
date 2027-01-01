# Next Frontend Documentation

> **MANDATORY FOR AI AGENTS — Read these guides BEFORE any code changes:**
>
> **FSD Architecture:** This app follows **Feature-Sliced Design** (FSD) orientation: `src/app`, `src/modules`, `src/shared`, `src/components`.
>
> **Module Ownership:** Module storefront UI must NOT be placed inside host-owned routes. Use proper module composition through `src/modules` and `src/shared`.
>
> **IMPORTANT RULES:**
> - **DO NOT duplicate transport/auth** — use shared contracts in `src/shared/lib` and `packages/*`
> - **DO NOT invent custom i18n** — use middleware locale and `@rustok/next-fluent`
> - **DO NOT write custom SEO runtime** — use `SeoPageContext` from backend + Next Metadata API adapter
> - **DO NOT hardcode `/en|/ru` in middleware** — get supported locales from message loaders
>
> **Related Guides for Rust Module UI Packages:**
> - [Module UI Package Guide](../../../docs/UI/module-package-architecture.md) — applies to Rust/Leptos module packages, not this Next.js host
> - [Storefront Contract](../../../docs/UI/storefront.md) — transport/auth/i18n parity requirements

Local documentation for `apps/next-frontend`.

## Purpose

`apps/next-frontend` is the Next.js storefront host for RusToK. It provides the React/Next storefront path, runs in parallel with `apps/storefront`, and must maintain parity with the Leptos storefront at the transport/auth/i18n/module contracts level.

Architecture classification: `apps/next-frontend` is a Next.js composition host, not an FFA host and not a module-owned UI package. It maintains route/context/transport parity through normal Next.js package ownership and shared contracts.

## Responsibility boundaries

- own the Next.js storefront host and its route composition;
- use shared frontend contracts for GraphQL, auth, forms and state;
- assemble the storefront through `src/app`, `src/modules`, `src/shared` and `src/components`;
- mount module-owned Next storefront surfaces from `packages/*` (currently `rustok-blog`,
  `rustok-product` and `search`);
- not duplicate transport/auth code across pages;
- not replace module-owned storefront UI contracts.

## Runtime contract

- host follows the FSD orientation of `src/app`, `src/modules`, `src/shared`, `src/components`;
- shared integration gateways live in `src/shared/lib/*`;
- backend API goes through `apps/server`;
- auth and transport contracts are reused through shared packages, not through ad-hoc clients;
- storefront host must stay synchronized with `apps/storefront` on route/i18n/auth contracts.
- locale-aware middleware should match the entire storefront surface without hardcoded `/en|/ru`
  filter; supported locales are taken from host-owned message loaders.
- Next Fluent receives the [deployment's trusted storefront hosts](../../../docs/UI/storefront.md#nextjs-on-multiple-web-domains).
  They are read at runtime. Use the existing Web-domain binding list or configure the
  single-site authority rather than disabling Next Fluent's production host check.
- query semantics for module-owned storefront surfaces must remain in parity with `apps/storefront`;
  host does not invent a separate schema/policy on top of backend and Leptos host contract.
- module availability reads reject missing tenant scope, GraphQL errors/partial data, malformed
  lists and responses at the server's unpaginated 100-item cap. Root provider, route guard and
  home composition show a localized retryable error rather than inventing an empty policy or a
  disabled-module 404. Exactly 100 enabled modules also fails closed until the owner exposes a
  complete and appropriately authorized projection. Retry uses `router.refresh()`; browser/SSR
  integration still needs verification. Leptos GraphQL rejects capped lists too, with localized
  error handling for its shell and generic module pages; separate module-owned routes and real
  Leptos SSR/CSR behavior remain to be verified.
- Search storefront composition lives in `src/features/search`: host passes route locale, tenant slug,
  enabled modules and the shared GraphQL executor, product-owned `packages/rustok-product` reads the
  public `storefrontCatalogSearchOptions(locale: String!)`, and `packages/search` receives only
  host-provided category/attribute option props.
- Blog storefront composition lives in `packages/rustok-blog`; it receives the host GraphQL executor
  and tenant context through the registry and must not use a package-local client or env-based tenant
  resolution/header construction.
- The built-in `/blog` route supplies the Blog package's archive view to the same section composition
  used by configured aliases. The base view can still render the published Page Builder homepage;
  archive and filter queries render the Blog view directly, and it remains the fallback when no
  homepage is assigned.
- The Fly host smoke suite has a focused Blog routing case using a fixture API. Set
  `FLY_HOST_NEXT_MODE=dev` and run `npm run test:e2e:fly-host -- -g "Blog composes"` for local
  route and portal coverage without making a production-build claim.

## Frontend contract

- GraphQL contract goes through shared storefront transport layer;
- auth/session contract goes through shared auth package boundary;
- forms/state contract reuses shared frontend packages;
- i18n route/layout contract must match platform storefront expectations.
- if a module-owned storefront surface uses query-driven state, Next host must maintain
  the same key semantics and canonical behavior as the Leptos storefront.
- SEO runtime is not duplicated in the host: canonical source of truth lives in `rustok-seo`, and the Next host acts only as an adapter layer on top of `SeoPageContext = route + document`.
- runtime transport policy for SEO in Next host: `REST primary + GraphQL secondary path` with typed semantic error mapping (`BAD_USER_INPUT`, `PERMISSION_DENIED`, `NOT_FOUND`, transport failures), without blanket `catch {}`.
- built-in Next Metadata API is considered the primary render target for SEO head; the shared metadata builder maps typed robots, Open Graph, Twitter, verification and alternates there without its own SEO source-of-truth in the host.
- `robots.ts` and `sitemap.ts` operate in runtime-driven mode through the SEO runtime source; host-local static rules are allowed only as an emergency fallback or rollout guard.
- Rollout guard for runtime robots/sitemap is set by the `NEXT_PUBLIC_SEO_NEXT_RUNTIME_SITEMAP_ENABLED` flag (or `SEO_NEXT_RUNTIME_SITEMAP_ENABLED` in server env).
- `SeoStructuredDataBlock` in the shared TypeScript contract preserves backend-provided `schemaKind`, `schemaType`, legacy `kind`, `source` and payload; Next host does not classify schema.org types locally and renders JSON-LD blocks as runtime-provided scripts.
- The Rust-host path is extracted into a separate support crate `rustok-seo-render`; the Next host remains a TypeScript adapter layer and does not attempt to share source-of-truth with it.

## Shared Storefront UI Components

Reusable storefront presentation components that are shared across multiple domain modules (blog, forum, product catalog, wiki) reside in `src/shared/ui/`:

- `TableOfContents` (`src/shared/ui/table-of-contents.tsx`):
  Universal, accessible Table of Contents navigation component with active section tracking via `IntersectionObserver`, auto-slug generation, smooth scrolling, and localized headers.
  - Used by:
    - Blog article detail (`/blog/[slug]`)
    - Forum topics and discussion threads (`/forum/[slug]`)
    - Long product descriptions and specification sheets (`/products/[slug]`)
    - Documentation and knowledge base articles (`/docs/[slug]`)
  - Architectural rule:
    Do NOT create separate micro-packages (e.g. `@rustok/toc`) or copy-paste ToC implementations across `packages/*`. Module-owned packages render their content inside standard containers (e.g., `[data-richtext]` or semantic IDs), and host routes/layouts compose `TableOfContents` beside them.
  - Key props: `contentSelector` (default: `'[data-richtext], #article-body, #product-description, #forum-post, main article'`), `locale`, `minHeadings` (default: 2), `levels` (default: `['h2', 'h3']`), `sticky` (default: true), `title`.

## D8/D9 SEO closeout contract

- This host owns the compile-free SEO evidence fixture and verifier used for D8 lightweight gates.
- The verifier intentionally does not compile the app; it checks contract shape, fallback semantics, route ownership, smoke assertions, docs sync rows, owner sign-off rows, targeted unit coverage inventory, integration matrix plan, live artifact manifest template, concrete per-file artifact templates and the deferred live evidence plan.
- Before final closeout, this host must attach live evidence for runtime `robots.ts`, `sitemap.ts`, home metadata and at least product/blog non-home metadata routes against a running backend.

## Interactions

- `apps/server` — backend/API provider;
- `apps/storefront` — parallel Leptos storefront host for contract parity;
- `crates/modules/rustok-*` and module-owned surfaces connect through the backend and frontend integration layer, not through host-local business logic.

## Verification

- The [Next Storefront CSP workflow](../../../.github/workflows/next-storefront-csp.yml) runs the focused unit and source gates, host typecheck, production build, Pages contracts, HTTP regressions and selected Chromium cases on security-related PRs without the full platform suite.
- `npm run test:csp` covers the request-local nonce entropy, nonce validation, strict-policy construction and document/RSC precedence over resource hints.
- After `npm run build`, `npm run test:csp-runtime` starts the production server and checks CSP/SSR nonce agreement, per-response uniqueness, rejection of a client-supplied nonce, cache headers, plain/dotted HTML 404s, strict plain-text resource 404s under conflicting hints, document-capable object/embed requests, and cacheable Next static assets.
- The proxy discards caller-supplied nonce and policy headers before any pass-through. Only explicit subresource destinations incapable of displaying HTML may bypass the document proxy; object/embed and ambiguous requests stay protected, HTML and RSC signals always take precedence, and ambiguous requests are not classified by filename extension.
- On a fresh production build with fixture API, `npm run test:e2e:fly-host -- --grep "production CSP|Blog composes|assigned site root|Forum heading fallback|shared demo links open the canonical Forum FAQ"` checks the scoped same-document-path published stylesheet and JSON-LD across real client navigation, nonce rotation on reload, exact artifact refusal and document-relative media resolution, and actual refusal of unnonced scripts, style elements and style attributes. Package-owned static host CSS supplies containment/capability/Forum rules even for empty authored CSS, which emits no inline style. The workflow also selects the Forum heading and mounted React capability cases. The observer records enforcing CSP directive names only. This is browser evidence for the Next fixture host, not real owner-service or deployed acceptance.
- `node scripts/verify/verify-csp-next-style-boundary.mjs` and the reporting/inline-style verifiers enforce the host's static CSP boundary; deployed/cross-stack response/header and visual smoke evidence remains a separate release gate.
- lint/typecheck runs across `apps/next-frontend`
- `npm run lint:blog` checks `packages/rustok-blog/src`; its flat-config entry
  explicitly matches TS/TSX and reuses the approved Next parser. An ignored-file
  diagnostic does not count as a successful module lint check.
- storefront route/i18n contract checks
- shared contract reconciliation with `docs/UI/storefront.md` and `docs/modules/manifest.md`

## Related documents

- [App README](../README.md)
- [Storefront docs](../../../docs/UI/storefront.md)
- [Manifest layer contract](../../../docs/modules/manifest.md)
- [Documentation map](../../../docs/index.md)

## SEO runtime parity evidence

- The quick fixture baseline for D7 lives in `contracts/seo/runtime-parity-fixtures.json` and covers four SEO runtime fallback scenarios: `module_disabled`, `not_found`, `permission_denied`, `transport_failure`.
- The same fixture establishes the route ownership matrix for owner modules `rustok-pages`, `rustok-product`, `rustok-blog`, `rustok-forum`: each row links Next route pattern, Rust storefront route and canonical `targetKind`.
- The minimal non-home smoke baseline currently captures two owner routes: `/modules/product?slug=demo-product` and `/modules/blog?slug=release-notes`; these routes verify metadata adapter assertions for canonical, robots, social metadata and JSON-LD blocks.
- The allowlist of acceptable long-tail differences is limited to host-level details: `metadataBase`, request-local CSP nonce and whitespace-only JSON-LD serialization differences; semantic payload equality remains mandatory.
- The lightweight verification without compilation runs via `npm run verify:seo-runtime-fixtures` from `apps/next-frontend`; it additionally checks the existence of docs rows, targeted unit coverage inventory, integration matrix plan, live artifact manifest template and key static symbols for Next SEO adapter, Rust renderer, Next Admin transport and Leptos storefront SEO runtime wiring.
- Live closeout artifact set must now explicitly include backend GraphQL/REST parity sample, before/after outbox/index counters, Next runtime robots/sitemap/metadata sample, Leptos `SeoPageContext` smoke, media descriptor fallback smoke and owner sign-off notes; for each file the fixture stores a separate must-capture checklist and blockers, and until live files are attached, D8/D9 remain pending.
- D8/D9 closeout guardrails additionally source-lock the runbook-to-artifact crosswalk, CI attachment metadata/redaction checklist, defect triage severity matrix and owner sign-off state machine, so that the live evidence packet cannot be promoted from static seed directly to signed without runtime artifacts and owner review; template files for required artifacts are located in `contracts/seo/live-evidence/templates/` and are verified by the same compile-free verifier.


### Pricing scope / RSC recheck (2026-10-30)

The endpoint-shared GraphQL client disables Apollo in-flight query deduplication,
because Apollo's document/variables key does not include tenant or Authorization
headers. `no-cache` alone does not prevent that cross-viewer request sharing. This
may repeat same-viewer queries; it does not introduce a per-token client registry.
Concurrent-scope regression sources exist in `src/shared/lib/graphql.test.mjs` and
were not executed by the agent.

`/[locale]/pricing` keeps server data loading and SEO in its route and wires the
shared executor inside `features/pricing/components/pricing-route-client.tsx`.
Ordinary functions must not be serialized through RSC props. Pricing-owned core
parses canonical URL fields and preserves original request intent when SSR loading
fails; invalid quantity never becomes an implicit one. The Product host reuses the
Pricing SDK's quantity parser. See the
[owner recheck](../../../crates/modules/rustok-pricing/docs/implementation-plan.md#targeted-recheck-2026-10-30)
for remaining runtime checks and unchanged Product buyer-flow boundaries.

## Product buyer and Cart auth scope (2026-10-30)

Product selection/quantity and Pricing request state are module-owned, retained across session
changes and URL-driven. Quote/added state and Cart recovery are actor/tenant-bound. The host adapts
the canonical `@rustok/ui-auth/browser` reader, without issuing/decoding/persisting credentials;
a foreign selected tenant refuses rather than replacing the resolved host. A bearer without its
tenant and a missing request tenant also refuse. The host invalidates old continuation fences
on tenant changes and unmount, observes page restores, and supplies Forum's browser observation
as well as Cart's. Forum may read public content without a bearer when credentials are refused;
its draft namespace requires the explicit route tenant and matching tenant ID. Mutations also check
fresh auth synchronously before IO. Server bearer tokens are not Client Component props.

Browser GraphQL uses same-origin `/api/graphql`, credentials and the configured `next.config.mjs`
API rewrite; there is no second route-local GraphQL proxy. Actual HttpOnly guest-cookie and
Set-Cookie forwarding still need mounted verification. Cart pending markers are local uncertainty
hints, not backend receipts or multi-tab locks; reset never deletes a Cart or cancels a request.
The source-only regression command is `npm run test:storefront-buyer` (not run by the agent).
Shared Input/NativeSelect/Label live in `packages/rustok-ui-controls`, with no host aliases or
Pricing/auth/domain policy. See the Product/Cart plans for the unexecuted release gates.

Explicit host locale matching delegates to the pinned next-fluent Unicode
locale utility after raw and canonical length checks. Invalid tags do not
become supported locales by chopping their first subtag. Storefront middleware
negotiation remains owned by the pinned next-fluent package.

The request-local CSP primitives shared with Next Admin live in `@rustok/next-security`; the storefront keeps its same-origin connection policy and enforced production behavior.
