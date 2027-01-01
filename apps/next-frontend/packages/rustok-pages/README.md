# @rustok/pages-frontend

> Storefront package for the `rustok-pages` module in the Next.js storefront (`apps/next-frontend`).

## Responsibilities

- Render published Page Builder landing pages directly via SSR without an `<iframe>`.
- Provide an Islands Architecture bridge (`FlyActionBridge`) that confines `fly:action` events to their landing, requests Cart controls, and hands purchases to Product for SKU validation, pricing and confirmation.
- Read a published page together with its published landing in one GraphQL request (`fetchPublishedPage`: id, status, locale, SEO fields and `landing { locale html css artifactHash }`).

Published Blog homepages created from **Editorial Blog** can mount scoped live
Blog cards into inert owner slots. Next.js uses the same authored order as
Leptos. The Blog host supplies published posts; editor preview data is not used
on public pages. Archive routes still use the standard Blog view.

## Architecture & Rendering Model

Published Page Builder landing artifacts in RusToK are pre-compiled and sanitized by the Page Builder compiler into static landing artifacts stored in PostgreSQL (`page_static_landing_artifacts`).

The published landing is the only source of markup the storefront renders. It is read as the typed GraphQL field `pageBySlug.landing`: body markup and stylesheet as separate fields, taken from the artifact that the reviewed publish bound to the page. The page body (`pageBySlug.body`) is the authoring document (`format: "grapesjs"`): it is not sanitized for rendering, the server returns it only to callers that may save or publish it, the storefront query does not request it, and no code path turns it into markup. A successful read with no published page or no eligible landing results in `notFound()`. Transport, GraphQL and invalid-response failures go to the storefront error screen, where **Try again** fetches the route again.

The Blog, Forum and Shop marker plans parse the published fragment using parse5 8.1.1 (the security-fix release also used in Next Admin). The parser identifies inert owner slots; it does not replace the backend's reviewed publication or sanitizer. The locked Pages owner tests cover marker semantics and HTML/CSS boundaries.

Rather than isolating the public storefront within a sandboxed `<iframe>`, `@rustok/pages-frontend` performs direct SSR HTML and CSS injection:

1. **Server Component (`PageBuilderContent`):**
   - Sends only the stylesheet descriptor (source, requested locale, effective artifact locale and exact artifact hash) to its client frame. A same-origin CSS-only owner read scopes the stylesheet via `scopeLandingCss` using `@scope` over the frame identity (artifact, locale and public path), remapping root selectors (`body`, `html`) to `:scope`.
   - Applies `isolation: isolate; contain: style layout` via the package-owned static `landing-host.css` imported by the host (not a style attribute or per-page style element) to the container: its own stacking context, and `position: fixed`/`absolute` content of the landing is laid out against the container instead of the viewport. Keeping landing *styles* off the host shell, navbar and footer is the job of the `@scope` wrapper above, not of `contain`.
   - `@scope` requires Chrome/Edge 118+, Safari 17.4+ or Firefox 128+; older browsers ignore the block and render the landing unstyled (the host is unaffected).
   - Links a same-origin stylesheet only for nonempty authored CSS. Its URL uses the exact public document pathname with a reserved query, so relative and query-only CSS resource references keep their meaning. The host proxy admits a stylesheet request before locale negotiation and rewrites it to the internal CSS handler. No inline style element is emitted, including for empty CSS. Host capability guards and matching Forum heading fallback rules live in the same static layer, whose important declarations outrank unlayered authored CSS.
   - Injects the sanitized HTML into `<div className="fly-page-body" dangerouslySetInnerHTML={{ __html: html }} />`.
   - Mounts the client island `<FlyActionBridge />`.

2. **Client Island (`FlyActionBridge` + canonical `fly-actions.js`):**
   - Side-effect imports `components/fly-actions.js` — a byte-exact copy of the canonical runtime asset the Rust storefront inlines (`crates/ui/fly/browser/assets/fly-actions.js`); it self-starts idempotently (SSR-safe) and exposes `globalThis.FlyActions`.
   - Natively handles DOM actions: `toggle_visibility`, `switch_tab`, `toggle_accordion`, `switch_slide` (incl. touch/swipe), `scroll_to`, `animate`. Targets and group traversal stay within the nearest landing, including when the host or another landing nests a group. Scroll and animation actions respect the target document's reduced-motion preference.
   - Handles host `emit_event` actions only; provider actions stay with their provider. Cart open/close/toggle use the actual Cart capability. While Cart is disabled, its controls and count are hidden and purchase handoffs are ignored; Product-only catalog links still work. An enabled Cart with an unconfirmed count displays it as unknown, not zero. Handler and counter updates occur in a layout effect so they reflect a committed capability change before subsequent host layout effects.
   - `add_to_cart`, `cart:add` and `buy_now` navigate to the Product buyer rather than mutating Cart from unpriced landing data. Same-context fragment links and `navigate` events resolve only inside their landing: missing, empty or malformed fragments never fall through to the host document. Fragment scrolling honors reduced motion; safe root-relative links use Next client routing.

- `PageBuilderContent` — React Component rendering scoped HTML + CSS + client action bridge.
- `FlyActionBridge` — Client Component handling interactive actions, cart integration, and dynamic island sync.
- `scopeLandingCss` — Utility wrapping styles with `@scope (.fly-page-container)` and remapping root selectors.
- `fly-actions.js` — Vendored byte-exact copy of the canonical action runtime asset (`crates/ui/fly/browser/assets/fly-actions.js`); imported for side effects only, typed by the sibling `fly-actions.d.ts` (`tsc` resolves `.js` → `.d.ts`; `allowJs` stays `false`). Never edit the copy by hand — re-copy it from the crate and keep `npm run verify:fly-actions-parity` green.
- `fetchPublishedPage` — One GraphQL read of the published page and its landing; returns `null` when no published page matches the slug and throws on any GraphQL error. `PageDetail`, `PageTranslation` and `PublishedLanding` are its types.

### Assigned storefront home

The locale root reads `storefrontHomePage(locale)` only when Pages is effective.
Metadata and rendering share one request-local owner projection including the
published landing. The landing replaces the built-in home content at the same
root URL, with the normal storefront layout, module providers, scoped styles,
same-origin stylesheet and Fly bridge. The assigned title and description feed root metadata
without changing root routing or robots. Unset, ineligible, partial or failed
results leave the built-in home intact. No draft document or page-by-slug
follow-up is read.

### Product category decoration

One optional tenant Pages assignment can supply shared published decoration for
the storefront's verified Product categories. It is read via
`storefrontCategoryLayout(locale)` only after Product admits the category and
Pages, Commerce and Product are effective. The artifact appears below the normal category
heading and above the live Product filters and results. The ordinary scoped
renderer, same-origin stylesheet and Fly bridge remain in use. No draft, raw
category ID, buyer parameters, catalog metadata or result controls are used in
selecting the artwork. Missing, failed and unpublished layouts are omitted.

### Assigned section homes

The Site root remains independent from the optional Shop, Blog and Forum
publications. The corresponding base overview supplies a typed
`storefrontSectionHome(section, locale)` query; Pages and the section's
owning modules must be effective for the same tenant and channel. Shop's
default route links to the separate live Product catalog. Blog and Forum
mount published decoration alongside their normal listings only in the base
view, never as a replacement for an owner listing, filter or detail route.

### Catalog handoff

The Product-gated `catalog:open` event opens the current locale's Product
catalog. Its optional `categoryId` and `search` payload fields become public
Product filters; the landing cannot supply a destination or buyer parameters.
See the [shared bridge contract](../../../../crates/modules/rustok-page-builder/storefront/README.md#catalog-purchase-and-cart-bridge).

### Shared purchase handoff

A landing `emit_event` for `add_to_cart`, `cart:add` or `buy_now` supplies a non-nil UUID
`variantId`, optional positive i32 `quantity` (default 1 only if omitted), and a same-origin,
root-relative `buyerHref` in the canonical shape `/[locale]/products/[handle]` or
`/products/[handle]`. Example:

```json
{"buyerHref":"/ru/products/cup?currency=AED","variantId":"11111111-1111-4111-8111-111111111111","quantity":2}
```

The Next host passes this to its Product page with `variant_id` and `quantity`; Leptos maps the
same payload to its `/[locale]/modules/products?handle=…` route. Duplicate query keys or supplied
`handle`, `variant_id`, `quantity`, `cart_id` or `axis.*` are refused. Product validates the SKU
and price context and asks for confirmation. A landing is not an authoritative price quote, and
the bridge does not call `addItem` or infer a locale, currency or product variant. See the
[Leptos bridge contract](../../../../crates/modules/rustok-page-builder/storefront/README.md#catalog-purchase-and-cart-bridge).

## Caching

The page route and its optional stylesheet are rendered per request and keep nothing in the Next.js data cache: `storefrontGraphql` sends every request with `cache: "no-store"`. `generateMetadata` and the page component share one read per request through React `cache`.

Nonempty authored CSS incurs a second, narrow GraphQL read (only locale, hash and CSS, plus page status where needed). The CSS handler independently re-admits the current publication and requires the exact hash and effective artifact locale; changed, disabled, or withdrawn publications never serve earlier CSS. A publication race can leave the preceding document unstyled until reload, but never attach mismatching styles. The link has a document-path-specific scope so retained resources cannot style another landing. All resource responses are private/no-store and nosniff; there is no new cache or public history endpoint.

The cache of the published landing lives in one place, on the server: `pageBySlug.landing` is read through the generation-aware Pages cache (60 s TTL, key rotated by every page event), the same cache the Rust storefront and the REST artifact endpoint use. A publish, an unpublish or a channel change is therefore visible on the next request, and there is no second cache to invalidate: the application has no revalidation endpoint and no revalidation secret.

## Preview

The storefront renders published content only and holds no author credential, so it has no Draft Mode. The working copy of a page is previewed in the Page Builder; the admin links to the storefront only for published pages.

## Storefront Parity

Both storefronts render the published landing and nothing else, and both receive it in the same shape (`locale`, `html`, `css`, `artifactHash`): this package and the headless Leptos build from `pageBySlug.landing`, the Leptos monolith build from its server adapter, which calls the same artifact owner. The canonical Leptos host route decides `not_found` for a published page without a landing, as Next does; the separately embedded Leptos page card can still render an empty-state notice.

`scopeLandingCss` has a Rust twin, `scope_landing_css` in `crates/modules/rustok-page-builder/storefront/src/css_scope.rs`, used by the Leptos storefront. Both must return the same text for the same stylesheet and selector. The shared vectors live in `crates/modules/rustok-page-builder/contracts/landing-css-scope-parity.json` and are asserted by `src/pages-frontend.test.mjs` and by the Rust unit tests; change the two implementations together and add a vector for every behaviour change. `apps/next-frontend/tests/e2e/landing-css-scope.spec.ts` gives the same vectors and a list of unbalanced and hostile stylesheets to a browser: for each one the CSS object model must hold exactly one `@scope` rule, the `<style>` element must hold all of the text, and a host element outside the landing must keep its style.

## Known Limitations / Pending Implementation

- **No fallback for browsers without `@scope`.** They drop the block and render the landing unstyled; there is no selector-prefixing fallback.
- **At-rules that define document-wide names are not confined.** `@keyframes`, `@font-face`, `@property` and similar keep their names global where a browser accepts them inside `@scope`.
- **No channel scoping.** The page request carries the tenant and the locale; the Next storefront has no channel selection, so the server applies its default channel resolution to both the page and its landing.
- **Landing markup is injected as received.** The package trusts the sanitized landing markup and adds no second sanitization pass before `dangerouslySetInnerHTML`.
- **Strict Next CSP host wiring is implemented, but acceptance is incomplete.** The Next storefront proxy issues a request-local nonce and strict policy in production (or with `RUSTOK_STRICT_CSP=1`); the published-page route passes the validated nonce to `PageBuilderContent`, uses an independently admitted same-origin authored stylesheet, while JSON-LD retains the HTML document nonce. The static host stylesheet is shared, not per-page. There are zero reviewed runtime style elements. The production HTTP test (`npm run test:csp-runtime` after `npm run build`) verifies nonce/policy agreement and rotation on the home response, rejection of a client-supplied nonce, no-store headers and nonce-compliant custom 404. It does not exercise a published landing or blog JSON-LD against live services. Fatal `global-error` rendering, broader Chromium coverage, real services and deployed CSP remain unverified. The same-path query resource preserves browser URL resolution without a CSS rewriting grammar; real channel/alias deployment and live owner acceptance remain separate from the fixture tests.
- **The HTML uses one GraphQL owner read; nonempty authored CSS requires one additional CSS-only owner read.** The Next storefront keeps no cache of its own; the server answers the landing part of that request from the Pages cache. The page record (status, translation, channel list) is read from the database on every request.
- **Mounted acceptance remains open.** `npm --prefix apps/next-frontend run test:e2e:fly` exercises the shipped browser assets and real React bridge, Product buyer and Cart components with fake router/translation/GraphQL boundaries, not a deployed Next host, live Product/Pricing services, or full accessibility/CSP/navigation behavior. It requires Playwright's Chromium (`npm --prefix apps/next-frontend run test:e2e:install`) or `PLAYWRIGHT_CHROMIUM_EXECUTABLE`. The Leptos Cart event consumer and the Leptos Product buyer's host-capability guard remain unwired.



### Open an exact Product from a landing

Use **Emit event** with `product:open` and Payload/input JSON, for example:

```json
{"productId":"11111111-1111-4111-8111-111111111111","variantId":"22222222-2222-4222-8222-222222222222"}
```

Both IDs must be non-nil UUIDs; omit `variantId` to open the product without a
pinned SKU. Next.js and Leptos preserve the host locale and use Product's
published read by ID, so translated handles do not affect this link. Product
still checks tenant, channel, publication and whether the variant belongs to
the product. The action does not accept URLs, pricing or quantities, does not
need Cart, and is hidden and ignored when Product is disabled.


### Live catalog in a published Shop layout

An assigned, published SHOP artifact may include `<div data-rustok-shop-catalog="v1"></div>`.
The host supplies the normal Product-owned Shop catalog for the admitted channel
and route locale. Pages requests that content only when the artifact can contain
the marker; after hydration a scoped React portal mounts it at the first matching
real element in that artifact. Other artifact types and draft views do not
activate this slot. Authored HTML is not replaced, and the outside catalog link
remains available without client JavaScript.
