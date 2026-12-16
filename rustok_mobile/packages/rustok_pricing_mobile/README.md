# rustok_pricing_mobile

Flutter module package for the public pricing atlas: the storefront pricing
catalog, channel/price-list/currency context and the selected product's
variant price matrix.

## Contract

Backed by the commerce owner resolvers (`storefrontPricingCatalog`,
`storefrontPricingChannels`, `storefrontActivePriceLists`,
`storefrontPricingProduct`) with the exact semantics of the Next.js
`@rustok/pricing-frontend` client:

- `load` runs one discovery call (catalog page 1 of 8, channels, active price
  lists) and one optional product call; the explicit handle wins, otherwise
  the first catalog item is selected; a `null` product is an unresolvable
  handle, not an error.
- Query admission (`normalizePricingQuery`) happens before any I/O: canonical
  non-nil UUIDs, three-letter uppercase currency, positive 32-bit quantity,
  non-empty channel slug, and "a currency is required for region, price list
  or quantity". No currency means inspection: quantity/region/price list are
  never transported (`pricingContextQuery`).
- Quote responses are asserted (`assertPricingQuoteResponse`): inspection
  reads must carry no quote metadata, quoted reads must echo the requested
  currency/quantity/scope with a valid RFC3339 `resolvedAt` (leap seconds
  allowed) and canonical selector halves. Money arithmetic stays owner-owned;
  amounts render exactly as sent.
- Discovery (channels, price lists, currency coverage) survives a failed
  re-quote so the user can correct the context; the product data never does.
- A partial GraphQL response with errors is a failed read.

## Screens

- `PricingScreen(onBack)` — header with the channel/price-list/currency
  selectors and quantity input (quote-only, validated on submit), the
  selected product's variant price matrix, and the catalog cards with
  selection toggling. Invalid contexts show
  `The price context in this link is invalid. Reset it before requesting prices.`
  with `Reset price context`; failed reads show `Failed to load pricing data`
  with `Retry`.

## Tests

`flutter test` — ports the invariants of
`apps/next-frontend/packages/rustok-pricing/src/core.test.mjs` (uuid/quantity
admission, inspection-vs-quote, context coherence rules, currency coverage,
RFC3339 observations) plus load sequencing and widget flows.

The host must override `pricingRepositoryProvider` before building the screen.
