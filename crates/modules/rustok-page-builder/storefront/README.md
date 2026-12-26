# RusToK Page Builder Storefront

Leptos storefront renderer for Page Builder documents with an optional authenticated inline editor.

## Responsibilities

- Render canonical Page Builder documents for storefront routes via `PageBuilderStorefront`.
- Render pre-compiled immutable static landing artifacts directly via `StaticLandingStorefront` (direct SSR HTML and scoped CSS without `<iframe>`).
- CSS scoping: every surface that emits project CSS (`PageBuilderStorefront`, `StaticLandingStorefront`, `LocalizedPageBuilderStorefront`, and the inline editor) wraps it in a native CSS `@scope` rule and remaps the document-level selectors (`body`, `html`, `:root`) to `:scope`, so landing styles do not reach the host shell, navbar, or footer. The scope root is the landing body element the surface renders itself (`LANDING_SCOPE_SELECTOR`, `[data-fly-page-body]`), not the `class` a host may replace. The container's `isolation: isolate; contain: style layout;` gives it its own stacking context and containing block; it does not confine CSS rules.
- Event and Navigation Bridge: inlines `FLY_STOREFRONT_BRIDGE_JS` for validated Product handoffs, Cart open/close/toggle requests and landing-local hash links and `navigate` events. Missing, empty or malformed fragments do not fall through to host-document navigation. Local fragment scrolling honors reduced motion. It never submits a purchase or assigns a price itself. When an admitted Blog, Forum or Shop owner block is mounted inside the landing, both storefronts register the exact host-owned DOM nodes with the document-local `rustok.fly.owner-surfaces` weak registry shared with the canonical Fly runtime. Owner links retain their native/router behavior and cannot be intercepted or selected by authored Fly actions. Authored fragments still cannot address live owner nodes; an authored attribute alone cannot claim owner scope.
- Inline lightweight `fly-actions.js` runtime when interactive actions (`data-fly-action`) are present. Trusted script/style elements receive the host's `UiCspNonce`, when supplied; author markup never receives it.
- Resolve locale-aware routes.
- Mount Fly inline editing only when the feature and host authorization allow it.

## Interactions

The crate consumes `rustok-page-builder`, `fly`, `fly-browser`, and optionally `fly-leptos`. Storefront hosts provide route, locale, and authorization context.
Published pages use `StaticLandingStorefront` to avoid an `<iframe>`. CSS rule containment has the limitations below; the same published action payload must work on both storefronts.

### Catalog, purchase and Cart bridge

A published landing can open the live Product catalog using **Emit event** with
the event name `catalog:open`. Leave the payload empty to open the full catalog,
or pass one or both public filters in **Payload/input JSON**:

```json
{"categoryId":"11111111-1111-4111-8111-111111111111","search":"coffee"}
```

The host uses its active route locale, not the landing content locale: Next.js
opens `/[locale]/products` and Leptos opens `/[locale]/modules/products`. Both
serialize the optional non-nil category UUID as `category_id` and the optional
trimmed title search as `search` (1–1022 UTF-8 bytes, no control characters).
Invalid filters show local feedback instead of navigating; other payload keys
cannot choose a route or set buyer parameters. The catalog opens on page one,
and Product still owns tenant admission, search, and category filtering. The
built-in Product Showcase starter uses the unfiltered action; no Product
records or offers are embedded in its artifact.

Both storefronts use the host's effective module projection, not the artifact.
Catalog actions require Product; purchase actions require Product and an active
Cart. When Cart is disabled, its typed controls, legacy Cart trigger and count
are hidden and its actions are ignored, including on already-published pages.
Next.js uses the Cart provider's capability; Leptos follows its host composition
and requires both Cart and Commerce to mount Cart. Provider actions and ordinary
editorial links keep their own contracts. The module owners still authorize
requests independently of the presentation layer.

For an `emit_event` named `add_to_cart`, `cart:add` or `buy_now`, the payload must supply a
non-nil UUID `variantId` and a root-relative `buyerHref` shaped as
`/[locale]/products/[handle]` (or `/products/[handle]`); optional `quantity` is a positive i32,
defaulting to 1 only when omitted. For example:

```json
{"buyerHref":"/ru/products/cup?currency=AED","variantId":"11111111-1111-4111-8111-111111111111","quantity":2}
```

The Next host routes that URL to its Product page. Leptos maps the same payload to
`/ru/modules/products?handle=cup&currency=AED&variant_id=…&quantity=2`. Duplicate query keys,
`handle`, `variant_id`, `quantity`, `cart_id` and `axis.*` in the supplied URL are rejected rather
than overwritten. The host resolves locale support; Product validates the actual SKU, obtains a
Pricing observation and asks the user to confirm. The bridge does not guess a SKU, price, locale or
currency and does not call Cart's add mutation. Invalid payloads show localized feedback.
Provider actions are left to their provider rather than interpreted as host events.

Cart open/close/toggle requests are cancelable `rustok:cart:{open,close,toggle}` events; an actual
host consumer must acknowledge an accepted request with `preventDefault()`. If the
Cart capability is enabled but no consumer acknowledges a request, the landing
reports `cart_unavailable`. A Cart owner can broadcast `rustok:cart:updated` with a
non-negative safe-integer `count` (or `itemCount`), or `{status: "unknown"}` to invalidate a previous
observation on a scope/restore change. Counts start unknown (`—`); on install the bridge asks the
enabled owner for its current observation with `rustok:cart:request-count`, and newly inserted landing
bodies are synchronized. The Leptos bridge also retires cached counts on Auth
or tenant notifications, relevant storage changes and pagehide; focus/pageshow
reset to unknown and request a fresh owner observation. Without an owner they
stay unknown. Neither an event nor an acknowledgement proves a cart mutation.

## Entry points

- `PageBuilderStorefront` — dynamic/preview renderer from GrapesJS project data with scoped CSS.
- `StaticLandingStorefront` — direct SSR renderer for pre-compiled landing artifact HTML and scoped CSS.
- `scope_landing_css` / `LANDING_SCOPE_SELECTOR` (`src/css_scope.rs`) — pure CSS scoping and root-selector remapping. It is the Rust twin of `scopeLandingCss` in `apps/next-frontend/packages/rustok-pages`; both are asserted against the shared vectors in `../contracts/landing-css-scope-parity.json` and must change together.
- `FLY_STOREFRONT_BRIDGE_JS` — browser bridge for `fly:action` cart and navigation events.
- `fly_browser` — re-export of Fly browser and action assets (`FLY_ACTIONS_JS`).
- `src/inline_edit.rs` — feature-gated editor integration.

## Known Limitations / Pending Implementation

- **Authenticated inline edit grants are single-commit.** Each grant is bound to one page, revision and project hash. After a successful edit, the host must persist the returned `project_data`, issue a fresh grant for the new revision/hash, and remount the component; the current client does not rotate grants or queue multiple edits under one grant. Authenticated inline editing accepts `First`, `Index` and stable `Id` page selections; `Slug` is intentionally rejected because it is not a stable grant identity. Unsupported selections are marked in SSR and reported through `on_error` after hydration.
- **No fallback for browsers without `@scope`.** It needs Chrome/Edge 118+, Safari 17.4+ or Firefox 128+. An older browser drops the whole block: the landing renders unstyled there (the host is unaffected). There is no selector-prefixing fallback.
- **At-rules that define document-wide names are not confined.** `@keyframes`, `@font-face`, `@property` and similar keep their names global where a browser accepts them inside `@scope`; a landing can still collide with a host animation or font name.
- **Landing markup is not scoped, only its stylesheet.** The body HTML is emitted as produced by the Fly sanitizer (`inner_html`); `scope_landing_css` adds no second sanitization pass.
- **Leptos Cart integration is not release-verified.** Source now mounts a shared Cart controller, event consumer and count publisher, and injects the host's Cart capability into Product. When assets or a valid owner are absent, controls remain unavailable and counts unknown. Synthetic bridge tests (including late installation) do not prove mounted WASM, tenant/auth transitions or owner-side admission.
- **Real host execution is not yet verified.** The added SSR/nonce and response-cache tests still need to compile and run in the real workspace, followed by mounted hydration, client navigation, CSP and accessibility checks. The isolated JavaScript browser tests do not prove those paths.

See the [Page Builder documentation](../docs/README.md) and the [module UI guide](../../../../docs/UI/module-package-implementation.md).

For the formal Rust API contract and guarantees, see [`CRATE_API.md`](CRATE_API.md).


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


For the published Shop home only, Pages may pass a trusted Product preview to
`StaticLandingStorefront`. The renderer stages it hidden outside the authored
landing body. The nonce-bearing bridge moves the appropriate sections into
the first usable dedicated slots in document order. New arrivals recognizes
`new-products-4-v1`, `new-products-v1` (8), and `new-products-12-v1` as
one slot kind. A dedicated slot may carry the inert
`data-rustok-shop-category` attribute with a canonical non-nil category UUID.
An absent or empty attribute means no filter; malformed dedicated slots are
ineligible. Product resolves that category and its descendants in the current
catalog scope; the marker grants no access or change of scope. Without a
dedicated slot, legacy `v1` still mounts categories and eight unfiltered
arrivals. No other landing, editor, or disabled owner can supply this
composition.


The inert Blog, Shop and Forum marker schemas and option parsers come from
`rustok-page-builder-ports`; the storefront's actual released-HTML discovery,
route/section filtering, empty-slot checks, host render callbacks and
admitted data access remain UI/runtime responsibilities. No authoring markers
carry authority or a provider URL.

The SSR profile obtains the shared Forum layout validator and empty-slot
predicate for authored markers directly from the opt-in Page Builder
ports `forum-layout-analysis` feature. It does not depend on the Builder
runtime for this artifact-local check. Native rendering remains separate.
