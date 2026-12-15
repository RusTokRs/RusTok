# @rustok/product-frontend

Next.js storefront client package for the `rustok-product` module (`crates/modules/rustok-product`).

## Responsibilities

- Renders storefront catalog Grid/List layouts, featured product sections, and rich product detail views.
  The full catalog toolbar switches layout through `view=list`, preserving the current page and
  discovery filters. Layout is presentation only and links back from Product detail retain it.
  Embedded grids and recommendation cards do not inherit the catalog layout.
  The filter sidebar is collapsed initially on narrow screens and permanent
  on desktop. Both presentations share one set of controls and URL state.
- The standalone catalog can switch between the default Grid and `view=list` without
  resetting the current results page or its controls. Catalog navigation and product
  return links retain the view; embedded previews keep their existing grid.
- The standalone catalog supports 12 (default), 24, or 48 products per page.
  Choosing a different size resets the page, not its discovery controls; the
  default omits `per_page` from generated links.
- Provides the built-in Shop overview: up to eight owner-projected root
  category links open the filtered catalog, and up to eight recently published
  products reuse the catalog grid. Category and product reads can fail
  independently; a successful empty product list is not a failed read.
  A published Page Builder Shop assignment takes precedence over this overview.
- Dedicated Page Builder New arrivals blocks can restrict their live preview to
  a structural category and its descendants. A resolved category name links to
  its ordinary catalog view, even when the preview is empty. The separate full
  catalog link retains the filter and newest-first sorting.
- Registers the `product-featured-catalog` slot in `home:afterHero`.
- A fulfilled standalone catalog shows an applied price range alongside other
  active filters, even when the mobile sidebar is closed or no products match.
  Removing it keeps the selected currency and other catalog controls.
- Standalone attribute facets show the first six owner buckets and every selected
  bucket by default. The disclosure shows only additional buckets already returned
  by the owner, without affecting counts, links, or the truncation hint.
- URL-driven facet filtering (`ProductFilters`) with drill-down counting, multi-select toggling,
  and query serialization (`attribute_filters`). The panel requests at most eight distinct, valid
  owner codes in catalog order. Advanced attribute input also accepts open domains and attributes
  outside the counted panel. A count failure is not an empty facet result.
  Filter actions use the storefront router to update the current route
  without a document reload; speculative facet-link requests are disabled.
- Product specifications presentation (`buildProductSpecifications`) with localized boolean labels (`Yes`/`No`, `Да`/`Нет`) and display-ready attributes.
- Authoritative pricing overlays (`mergeProductPricing`) joining strictly by variant ID without numeric coercion or stale fallback.
- Typed GraphQL data fetching operations (`STOREFRONT_PRODUCTS_QUERY`, `STOREFRONT_PRODUCT_QUERY`, `STOREFRONT_PRICING_PRODUCT_QUERY`, `STOREFRONT_CATALOG_FACETS_QUERY`, `STOREFRONT_CATALOG_SEARCH_OPTIONS_QUERY`).

## Architecture & Integration

`@rustok/product-frontend` implements Fluid Frontend Architecture (FFA) principles:
- Framework-agnostic view-model helpers in `catalog/pricing.ts`, `catalog/facets.ts`, and `catalog/specifications.ts`.
- The Product buyer validates a real SKU and quantity, obtains a correlated Pricing observation,
  and requires a separate buyer confirmation before calling `@rustok/cart-frontend`. The add
  control is unavailable while Cart is disabled, restoring, mutating or unconfirmed; a disabled
  Cart is explained rather than leaving an enabled, ineffective button. A capability change
  creates a new quote scope. Selection edits merge into the live URL, preserving unrelated query
  values and the fragment. A different path or changed Product, Pricing, or Cart selector blocks
  stale writes and purchase confirmation until the route is loaded again. A disabled or unresolved
  Cart leaves the current URL reference untouched. Before sending a line add, Cart rechecks the
  confirmed Product selection and route, including after creating a new cart. Navigation can
  stop that unsent line add, not a request that was already transmitted.
  After the Cart owner confirms the add, the drawer opens. The separate success
  notice and reopen control are scoped to the same buyer selection, Cart owner,
  and confirmed cart, and do not reuse the add button as a success indicator.
- Product detail puts the title and available vendor above the current Pricing quote.
  The quote and compare-at price precede SKU controls. Quantity and Add to cart
  share a wrapping row; Checkout still requires the same confirmed Cart.
  Below the purchase controls, the selected variant's catalog SKU is shown only
  if it is populated; no variant UUID is substituted.
  A Category link below purchase shares the breadcrumb's one verified directory
  read and carries only the category filter, not buyer or discovery state.
  The same area lists the product's localized tags. Only a unique owner-issued
  tag identity becomes a clean catalog link. The exact filter stays applied
  across pagination, sorting, search and other controls, and can be removed
  independently. The generic tag chip never displays an internal UUID.
- The optional Brand label uses the localized public projection for the product's
  sole active, admitted primary Brand. It is separate from vendor text.
- Product detail copies a same-origin link to the exact Product and, if selected, its exact
  current SKU. The share link includes no buyer session, Cart, Pricing, or other route state.
  A read-only selected field is provided when clipboard access is unavailable.
- The optional same-brand rail reads one channel-scoped catalog page for the admitted Product's
  single primary Brand attachment. The public catalog admits active brands and the rail displays
  up to eight other published unique products. Compact cards sit beside the purchase area on wide
  screens and stack below it on narrower ones. An empty rail leaves the buyer at full width.
  The rail does not use vendor text, prices, or buyer URL context.
  The admitted primary Brand name opens a clean, exact `brand_id` catalog filter.
  The result grid and attribute counts share that scope, and removing Brand keeps
  the other catalog controls. The filter never uses vendor text as membership.
  The optional Brand directory searches active owner names and renders at
  most 24 results; `brand_search` is sidebar state, not a Product filter.
- Product detail breadcrumbs use clean localized Home and Catalog routes, plus the Product
  owner's primary Category only when the live catalog options supply its exact label. Missing
  taxonomy leaves the basic trail intact. The separate catalog return uses the initial Product
  link's discovery controls, including the admitted catalog page and sidebar brand search.
  Product card URLs omit attribute selections over their encoded discovery budget (8 KiB)
  to reserve space for buyer selectors; the catalog return itself does not impose that budget.
- A confirmed add retains the Cart drawer and offers a Checkout link beside Open cart while
  the same SKU, buyer, Cart owner and active nonempty Cart are still confirmed and Commerce
  and Cart remain enabled. The link is Cart-owned and pins only its ID; it never starts checkout.
- Quantity entry supports typing and explicit minus/plus controls with the same Product quote
  revision path. Both use the existing request bounds rather than local inventory limits; minus
  never changes invalid input, while plus recovers it to one.
- Exact selected SKUs show a quantity-aware availability badge directly from Product, before
  Pricing or Cart resolves. The badge gives no stock counts or delivery promises and does not
  replace the buyer's separate purchase checks.
- The localized Shop overview has its own `/shop` entry, admitted by Commerce and Product.
  Its heading and link to the live /products catalog remain present with or without Pages decoration.
- A verified category heading has breadcrumbs from all categories through its confirmed
  ancestors to the current category, plus links to immediate subcategories. A leaf with a
  verified parent can instead link to up to eight other categories under that same parent,
  in directory order. The hierarchy comes from owner IDs, not display paths. If the ancestor
  chain is invalid, keep only all categories and the verified current category. These links
  retain valid display currency and reset result controls. The Product query and Page Builder
  decoration are unchanged.
- SEO-ready metadata and a responsive media gallery. Featured Product media starts selected;
  equal positions retain the owner's attachment order. The main photo and compact
  start-side thumbnail rail follow the desktop Martfury layout. On narrower screens,
  the thumbnails scroll horizontally below the photo. The selected thumbnail uses
  the storefront accent and retains a separate keyboard-focus indicator. The [Martfury React Product Default](https://martfury.nouhtml5.com/product/15)
  reference informs the photo opening affordance and dark full-screen viewer: click
  the large photo, with the counter and compact controls at the top. Product still
  owns the photos and retains its multi-photo sequence, Escape dismissal, and original
  link. The photo switches between fit and 2×; the enlarged image scrolls within the
  modal, and photo navigation returns to fit. In fit mode, a single-finger horizontal
  swipe on the photo moves to the adjacent image; swipes never change the image
  while zoomed. The original link remains the fallback when a modal cannot open.
- The buyer displays short option axes as keyboard-native text swatches, with the shared native
  select retained for longer lists. A choice shows a 32px attachment thumbnail beside its text
  only when all compatible SKU tuples share that exact deliverable Product attachment. Disabled,
  missing, conflicting or undeliverable attachments remain text-only; the product cover is not
  substituted. This visual preview does not change SKU selection or quote behavior.
- Catalog cards link to the pinned Product identity and carry the explicit display
  currency into the buyer route. They do not copy a SKU or quote selectors from
  another product, and the prices on the grid remain catalog snapshots.
  A full catalog card also carries its discovery filters and page so the buyer
  can return to the same results. The return link always targets the current
  locale's catalog and never includes buyer, payment, or cart identifiers.
  Oversized attribute selections are dropped rather than exceeding the buyer
  URL budget.
- Catalog rows and optional search options load independently. Missing or incomplete GraphQL
  responses are not empty results. On a failed catalog read, the retry link reloads
  the same storefront view with the search, filters, category, currency, sort and
  page intact. When optional filters or counts fail, the catalog warns
  without hiding published rows. The detail read treats explicit null as a missing product,
  not an omitted response field. Catalog pagination changes only the URL page, falls back to
  page one for malformed values, and provides a way back from empty later pages.
  The standalone Product catalog uses the shared compact page window when the
  owner's total, slice size, and continuation agree; otherwise it shows only
  adjacent navigation. These links preserve discovery state and do not
  prefetch other result pages. Page links target the start of the results and
  move keyboard focus after a successful page change; other catalog controls
  do not opt into that focus change. Embedded previews do not expose pagination.
  The regular catalog shows the applied search above results, with a quick
  action to clear just that search and start from page one. The category,
  attribute filters, display currency, and sorting are kept. Active attribute
  selections are likewise shown above results and can be removed individually
  without clearing the search or other selections.
  When catalog search or attribute filters return zero matches, the empty-state
  link clears them and restarts at page one, keeping the section, currency and
  sorting. A later page that went empty still links to the first page of the
  same result set; embedded Shop previews do not show catalog recovery controls.
  The full catalog shows the result range even on a single page. Resetting filters
  clears paging and discovery controls without removing the display currency.
  The results toolbar offers all four owner-supported date orders; selecting one
  keeps the filters and currency in the URL and returns to the first page.

## Verification

Run scoped tests:
```bash
npm --prefix apps/next-frontend run test:product
npm --prefix apps/next-frontend run test:storefront-buyer
```

Run host type check:
```bash
npm --prefix apps/next-frontend run typecheck
```

`npm --prefix apps/next-frontend run test:e2e:fly` includes a targeted test of the actual Product
buyer, Cart provider and Page Builder bridge with fake routing, translations and GraphQL. It does
not replace mounted-host, live Pricing/Cart or deployed checkout verification.

The Product page shows links to the description and specifications when both
are present. These links and the full content work without hydration. Empty
descriptions and specification rows are not rendered. The SKU gallery
selection uses only the same deliverable photos shown by the gallery.

When both description and specifications contain content, Product detail progressively
enhances its existing fragment links into accessible tabs. SSR keeps both sections and
matching external fragments still reveal their panels after hydration. Tab interaction
stays local and does not change the buyer URL; a lone section remains standalone.
