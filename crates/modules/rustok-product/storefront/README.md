# rustok-product-storefront

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

## Purpose

For full public interface and contract definitions, see [CRATE_API.md](CRATE_API.md).

`rustok-product-storefront` provides the module-owned Leptos storefront route for
published catalog discovery.

Product's SSR feature does not enable native Cart server functions. The
buyer view can render without Commerce; it stays read-only without the
host's Cart buyer capability. The selected Commerce storefront composition
wires Cart SSR and the optional buyer assets explicitly.

For requests with a resolved channel, the native backend checks the exact
tenant, channel ID and slug through the host-selected
`ChannelPublicModuleReadPort`. Missing or denied admission never falls back to
Channel SQL. Optional Brand, Pricing, Media, and recommendations use the
same provider and existing request deadline; they retain their existing
unavailable behavior. Requests without a channel keep tenant-only admission.

## Responsibilities

- On the SSR catalog route, the Product navigation asset submits discovery GET
  actions asynchronously and replaces only Product markup, keeping applied
  values in the URL and restoring them on browser Back/Forward. Plain links
  and GET forms work without JavaScript. Buyer controls, product links and
  other modules are not intercepted. The toolbar switches Grid/List using
  `view=list` as presentation state. It retains the current page and scope
  and does not send the layout to the Product or Pricing owner. Embedded
  previews remain grids. A successful catalog listing, even without matching
  products, shows its applied price range above the results. Clearing that
  range keeps the currency and other discovery filters and starts at page one.
  The standalone catalog shows 12 (default), 24, or 48 products per page. Size
  changes start at page one while retaining filters. Catalog pagination numbers
  are bounded and appear only when the owner total, current slice and next-page flag agree. Otherwise
  available previous/next links or the empty-page recovery remain. Page links
  target the start of the results natively; the catalog enhancement focuses
  and scrolls to results after a successful explicit page change only. A retry
  retains that behavior without moving the viewport on a failed read.
  On narrow screens the existing filters are under a native disclosure, closed
  initially, with a permanent desktop sidebar. Catalog refresh keeps the panel
  open and restores focus to an equivalent filter control when available.
  An unchanged Page Builder category
  layout stays mounted; switching to a different published layout uses a
  normal document navigation to deliver its CSP and assets.
- The standalone catalog keeps the first six values and every selected value
  visible per attribute. A native disclosure shows additional owner-returned
  values, not the full domain; any truncation hint stays visible. Catalog AJAX
  restores open disclosures for the same facet.
- Request up to eight distinct, valid facet codes in catalog order. The advanced
  attribute input also accepts open domains and attributes outside the counted
  panel, through the same URL selection as the Product list.
- Render the public catalog rail and selected product detail for the current
  tenant. A selected-product read failure is shown in the detail pane while the
  catalog grid continues to show the published results from the selected transport.
  Catalog cards use the shared Leptos UI primitives, a two-column mobile grid,
  and a single link to open the selected buyer panel. That link retains catalog
  search, category, tag, brand, attribute and price filters, brand search,
  sorting, layout, page and display currency without copying the previous
  product's SKU, Cart, or quote selectors. Back to catalog opens the mounted
  catalog results with the same discovery state. The price range rides the
  detail URL for return navigation only; it does not change the buyer quote.
  Detail breadcrumbs link to the localized home and clean Catalog route.
  A primary category appears only if its exact ID resolves in the existing
  Product catalog options. Its link carries only the category filter, while
  the current entry uses the same localized title as the detail header.
  When description and specifications are both present, the Product detail
  adapter enhances their fragment anchors into a keyboard-operable tab list.
  Description is the default; direct section fragments select the corresponding
  panel, while ordinary tab activation never changes the URL or buyer state.
  Both sections and their anchors remain accessible without JavaScript, and
  a single available section is rendered by itself.
  Catalog card prices and compare-at labels come from Product's
  catalog snapshot, not from the buyer quote. The published Page Builder Product
  Showcase can open this route via the host's locale-aware `catalog:open` action.
  The optional localized Brand label comes from the sole active primary Brand,
  admitted by tenant and channel policy. It never falls back to vendor text and
  does not depend on the Same Brand rail having items.
  Product detail puts the title and available vendor above the current Pricing
  quote, followed by SKU options. Quantity and Add to cart share a wrapping row;
  Checkout remains scoped to the confirmed Cart.
  The selected variant's catalog SKU appears below the purchase controls only
  when populated, independently of price, availability, and Cart state.
  The Category link below purchase uses the same verified category and clean
  catalog URL as the breadcrumb, with no extra request or buyer dependency.
  The same area lists the product's localized tags. Only a unique owner-issued
  tag identity becomes a clean catalog link. The exact filter stays applied
  across pagination, sorting, search and other controls, and can be removed
  independently. The generic tag chip never displays an internal UUID.
  Product detail places the owner-ordered photo gallery beside the existing
  buyer panel on wide screens and stacks them on small screens. Inside the gallery,
  compact thumbnails run vertically beside the large photo on wide screens and
  scroll horizontally beneath it on narrow ones. The current thumbnail uses the
  storefront accent. Selection uses native labeled radios and does not depend
  on buyer hydration or modify the Product/Cart request state. With the Product
  detail asset, on-photo arrow buttons wrap through multiple photos in the
  same order as the thumbnails, announce the selected position, and keep the
  thumbnail visible without scrolling the page. The thumbnails work without
  JavaScript. The initial photo loads eagerly; other main images are lazy.
  Full-size photo links keep a direct safe media link as the no-JavaScript
  fallback. When the standalone gallery asset is available, that control opens
  a viewport-sized native dialog from the active SKU or thumbnail photo.
  Inside the dialog, previous/next buttons and arrow keys wrap through photos;
  Escape closes it and focus returns to the opener. The dialog does not change
  buyer or thumbnail selection.
  The Product detail asset is independent of Cart and the Product buyer WASM.
  The copy action shares a same-origin Product identity link with an optional
  exact SKU; pricing, quantity, search, Cart and other session selectors are
  excluded. The original link is usable without the asset, and a read-only
  copy field is provided if Clipboard access is unavailable. Variant
  options are labeled controls backed by the Product owner's existing axis and
  quote state. A swatch shows a thumbnail only when every SKU compatible with
  the other selected options uses the same available Product photo attachment.
  Missing photos and ambiguous combinations keep the text-only label.
  The exact SKU availability badge reads the Product inventory snapshot before
  any quote or Cart action. It distinguishes in-stock demand, out of stock,
  backorderable demand and unavailable quantities without showing stock counts
  or promising delivery. Invalid quantity input is treated as one only for the
  badge; Cart still rechecks stock and validates the requested quantity.
  The editable quantity field also has step buttons bounded to positive i32
  values. An explicit increase from invalid input resets it to one; blocked
  steps leave the current quantity and quote unchanged. Stock does not clamp
  the shopper’s requested quantity.
  A SKU can point to an attachment in that product’s gallery. The
  initial SSR selection and later exact SKU changes select that photo (or the
  product cover when none is assigned); shoppers can then browse thumbnails
  independently. Page Builder purchase links continue to use the existing SKU
  and quantity handoff.
  The optional Product Relations storefront rail appears below detail only for
  admitted related items. Native delivery uses the trusted Product storefront
  scope, effective tenant/channel activation and the existing Media URL resolver.
  A standalone GraphQL client fetches the same Product Relations projection.
  Relation read failures or an empty result do not remove the Product detail.
  The independent Same Brand rail uses one channel-scoped published Product
  catalog page only when the current Product has a sole active primary Brand.
  It excludes the current Product and duplicates, renders at most eight links,
  and neither requests a display currency nor renders prices or buyer state.
  The compact rail sits beside the purchase area on wide screens, stacks below
  it on narrower ones, and leaves no sidebar when empty.
  The admitted primary Brand name opens the exact Brand scope. Listing and
  attribute counts share Product membership, and Brand can be removed separately
  even when the old selection is no longer available. The optional sidebar
  directory searches up to 24 active Brand names per response. Its
  `brand_search` affects that picker only; selecting a Brand applies
  `brand_id` to the Product grid and attribute facets.
  The scoped buyer island updates the Product Relations rails after explicit currency changes:
  stale prices vanish immediately, links retain the new currency, and only
  identity-matched quotes from the live Cart/auth scope can be displayed.
  The original card order and images stay in place.
  The GraphQL adapter distinguishes a missing response field from an explicit null
  product. It decodes camelCase search options separately from the native payload.
  On wider screens, search and facets sit beside the results in a two-column layout;
  on phones, the same panel precedes the grid. Resetting filters returns to the first
  page and keeps the display currency. The results toolbar exposes the four
  owner-supported date orders using links that preserve filters and currency and
  return to the first page without hydration. Facet failures leave the already loaded
  category options usable. An admitted category route uses the same options
  resource to show its localized heading, breadcrumbs through the verified full
  ancestor chain, and direct structural children. For a leaf with a verified
  parent, the header can instead link to up to eight sibling categories in
  directory order. An invalid ancestor chain leaves only all categories and
  the verified current category, with no child or sibling links. Navigation
  resets to page one and retains only an explicit display currency. The catalog
  still resolves descendants and filters through the Product owner.
  The hosted document may provide a decoration slot for this verified category
  only after the Product list succeeds; it never owns the category heading,
  results, filters, or routes. The rail passes the URL page
  to both native and GraphQL list reads (12 rows per page), while facet counts ignore pagination.
  Page links preserve the query. Above the regular catalog results, the applied
  search has a separate clear action that resets the page but keeps the category,
  attribute filters, display currency and sorting. Each active attribute
  selection also has a separate action above the results; removing one keeps
  the search and the other selections.
  When the regular catalog read fails, a document link retries the same
  page with the admitted category, search, filters, currency, and order.
  A failed read never becomes an empty result. An empty later page with
  matching products links back to page one without changing filters. When the owner reports zero
  matches for a search or attribute filter, the recovery link clears those
  filters and the page but keeps the category, currency and selected sorting.
  An empty unfiltered category, failed read or embedded Shop preview does not
  offer this recovery. Storefront core owns the localized navigation and
  empty-page labels.
- Keep storefront route/query state normalization, selected-product view-model
  composition, pricing/seller formatting, pricing-context sanitization/defaulting,
  and pricing deep-link construction in framework-agnostic `src/core.rs`, so
  Leptos remains a thin host-context/render adapter before calling transport.
- Read storefront product data through `src/transport/`, which keeps native
  `#[server]` functions backed by `rustok-product::CatalogService` as the
  preferred path.
- Build native storefront services from `HostRuntimeContext` DB and typed
  `TransactionalEventBus` host handles without a package-local framework runtime
  or framework-specific outbox adapter.
- Keep the existing GraphQL storefront contract as a parallel fallback adapter in
  `src/transport/graphql_adapter.rs`.
- Preserve host-visible native/GraphQL selected-path failure evidence through
  `ProductTransportError`, core `ProductTransportErrorDomEvidence`, and the
  Leptos error adapter data attributes (`data-product-transport-*`).
- Treat `storefrontProduct -> variants.prices` as a catalog compatibility
  snapshot and show resolved price data through a separate pricing-module hook
  backed by `rustok-pricing` in native server functions and the parallel GraphQL path.
- Surfaces `seller_id` as the storefront seller boundary while keeping `vendor`
  as a merchandising/display label only.
- Links directly into `rustok-pricing/storefront` with the current handle and
  pricing context so catalog browsing can pivot into pricing inspection without
  rebuilding the query state by hand.
- Consume the host-provided effective locale from `UiRouteContext` and resolve selected product copy against that locale before falling back to another translation.
- Render the catalog facet panel (`ui::leptos::CatalogFacetFilters`) from the owner-resolved facet
  contract: every bucket is a link that flips one `code=value` selection in the URL
  (`core::build_catalog_facet_toggle_query`), unbounded facet domains keep the free-form filter
  input, and the panel owns no client-side state. Facet semantics come from the shared
  `rustok-grid` contract; counting stays Product-owned.

## Entry points

- `ProductView` re-exported from `ui::leptos`
- `core::build_route_input`
- `core::build_selected_product_view_model`
- `core::build_pricing_href`
- `transport::fetch_products`
- `transport::fetch_catalog_facets`
- `ui::leptos::CatalogFacetFilters`

See also `../README.md` and `../docs/README.md`.


## Native Pricing public errors (2026-10-18)

The native Pricing error adapter delegates Foundation/Core/Rich classification and bounded
service diagnostics to `rustok-pricing::map_pricing_service_error`; it renders only static
message/code and a fresh reference. It no longer logs the original pricing error or maintains
a transport-local classifier. See the [Pricing owner contract](../../rustok-pricing/docs/pricing-owner-port-error-safety.md#nested-error-and-public-consumer-continuation-2026-10-18).
Success projections and price contexts are unchanged. Source-only guards and formatting do
not certify compilation, SSR execution, or other catalog context-extractor diagnostics.


## Native storefront context admission (2026-10-18)

Catalog list, facets, detail/Pricing and search options now require the canonical trusted
`RequestContext` before owner reads. Extractor rejection is no longer treated as an absent
optional context; valid anonymous/no-channel contexts remain allowed. Raw rejection/channel/
locale/correlation payload is removed from affected context diagnostics. See the
[current contract](../docs/product-public-error-diagnostic-safety.md#native-storefront-context-admission-continuation-2026-10-18).
This is source-only, unintegrated work: five new negative guard scenarios are unrun;
compilation, host middleware composition and mounted behavior remain maintainer gates.


## Pricing quote foundation (2026-10-29)

Native effective-price reads use Pricing's bounded batch port, matching GraphQL
source/context/time projections. The preview correlates by Product-owned SKU UUID,
not independent first-item ordering, and an explicit unpriced context never substitutes
a raw catalog/base-price row. Missing Pricing and unpriced results are distinct in the
Next Product projection/presentation. This does not complete the buyer flow: real
sparse tuples, strict route/context refusal, live quantity refresh and cart-context
handoff remain in the [Product plan](../docs/implementation-plan.md). No tests, Rust
compilation, database or mounted verification are certified by these source changes.

## Sparse Product buyer (2026-10-30)

The buyer source now selects real axis tuples, binds SKU/quantity to fresh authoritative quotes,
and hands exact ordinary context to Commerce/Cart. The historical pending description above is
superseded at the source level, not by runtime certification. See the [current Product plan](../docs/implementation-plan.md#buyer-source-implementation-and-handoff-2026-10-30)
for contracts, bounds, recovery semantics, build instructions and unexecuted release gates.

**Open verification blocker:** the host now injects the same reactive Cart capability/controller
into Product and the drawer in source; a detached buyer remains read-only. Product quote and add
cycles read the current owner generations rather than a memoized admission cycle.
Browser quote display, selection feedback and late add success are fenced by the
verified quote context as well as input, auth, Cart policy and route changes;
server admission remains independent. The host returns the effective selection URL, retaining the current Cart reference and
the selected handle (including catalog auto-selection) rather than reusing a stale snapshot.
A confirmed add for the current buyer cycle opens the Cart owner's drawer
when mounted. A separate notice can reopen that drawer without another
mutation. An obsolete input, retired scope or unconfirmed response cannot
trigger it. This notice also offers Checkout while the Cart owner still
confirms the exact Add receipt, active Cart and current Product SKU. The
link uses the mounted Commerce route and performs no Cart write or
automatic navigation.

Locked native/WASM builds and mounted capability, actor, navigation,
in-flight and real-service evidence are still required before release.
See the [shared storefront continuation](../../../../docs/modules/page-builder-backlog.md#storefront-and-identity-continuation-2026-11-13--open).

The Product page shows links to the description and specifications when both
are present. These links and the full content work without hydration. Empty
descriptions and specification rows are not rendered. The SKU gallery
selection uses only the same deliverable photos shown by the gallery.
The [Martfury React Product Default](https://martfury.nouhtml5.com/product/15)
reference informs the direct photo opening and dark full-screen layout, with a
counter and compact controls at the top. Product owns the photos and preserves
multi-photo viewing. The shared zoom control switches between fit and 2×.
The enlarged image scrolls inside the dialog; navigating to a different photo
or reopening starts in fit mode. In fit mode, one horizontal touch swipe
switches photos. At 2×, touch scrolls the image instead. The native
original-image link remains available.


The default Commerce Shop home uses the Product-owned `ShopCatalogPreview`:
up to eight category cards from the admitted directory and up to eight
published products, reusing the catalog's product grid. Category cards show
the root and at most three direct subcategory links in directory order, using
the same data for the built-in and Page Builder Shop landings. Every link
opens the normal catalog with `category_id`, so descendants follow the same
Product rules. A root card uses its exact Taxonomy image reference only if
Media is admitted for the active tenant and channel and returns a public delivery
URL. Missing or unavailable images retain the decorative icon. The optional
Shop read resolves at most eight roots and never exposes internal reference
fields or performs image reads for ordinary catalog filters. Category image
authoring is available in the Product categories workspaces in Next Admin and
Leptos Admin when the selected deployment, permissions and modules admit it.
The server-side Taxonomy thumbnail command accepts an exact category and a
presentation revision; the Media picker never saves merely by selecting a file. The preview does not fetch a selected
detail, quotes, or facets. A published dedicated New arrivals slot can show up
to 4, 8, or 12 cards. The first eligible slot determines the bounded catalog
read, with an optional structural category and its descendants. The newest
catalog link keeps that scope and the publication order. The separate link
labeled with the category name opens the same category in the ordinary catalog
without forcing the newest sort. It is available even when the category has no
new arrivals, but not when the category cannot be confirmed in the current
public directory. The native and legacy combined previews still show up to
eight unfiltered arrivals. `ShopCatalogSearch` is a native
GET form targeting the admitted localized Product route. It submits only the
`search` field and uses the existing catalog filtering, with no custom search
endpoint or extra read on the Shop page. Catalog and category retrieval
errors are independent,
and only a successful empty list shows the empty catalog message.
