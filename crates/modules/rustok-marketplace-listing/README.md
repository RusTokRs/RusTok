# rustok-marketplace-listing

## Purpose

`rustok-marketplace-listing` owns seller listing identity, versioned commercial
terms, lifecycle, approval, and deterministic eligibility projections for the
RusToK Marketplace Family.

## Responsibilities

- Keep one listing identity per tenant, seller, master variant, market, and
  channel scope.
- Keep seller SKU uniqueness inside seller scope.
- Store commercial references in immutable listing-term versions instead of
  copying product, pricing, inventory, or fulfillment owner data.
- Resolve seller and master variant references only through typed owner ports.
- Own draft, review, publish, suspend, reactivate, and archive transitions.
- Persist command receipts atomically with owner writes, immutable internal
  timeline events, sealed external contract events, and typed response snapshots.
- Publish external listing events through the supplied Events writer without
  exposing moderation prose, arbitrary owner metadata, or imported legacy snapshots.
- Receive the owner `TransactionalEventBus` from host composition; command and receipt
  executors never construct their own event transport.
- Publish deterministic eligibility with explicit reason codes.
- Avoid buy-box ranking; selection policy belongs to a later Marketplace Family
  capability.

## Translation boundary

The current Listing owner model has no listing-local translatable presentation
copy and therefore must not register a broad `marketplace_listing` Translation
target.

- Master Product/Variant presentation remains Product-owned and is consumed by
  reference rather than copied into a listing.
- Seller presentation remains Marketplace Seller-owned.
- `seller_sku`, `market_slug`, and `channel_slug` are stable identifiers, not
  localizable copy.
- Versioned `pricing_reference`, `inventory_reference`, and
  `fulfillment_profile_slug` values are commercial/operational references and
  must not enter Translation.
- Lifecycle/approval state is enum-like owner state. Listing metadata and
  review/suspension notes are operational evidence and are not an implicit
  translation surface.

If Listing later introduces seller-authored merchandising copy, it must first
receive explicit owner-local localized storage, exact source/target revision
semantics, idempotent owner apply, lifecycle/change evidence, and a new narrow
resource kind. Translation must not infer that future target from arbitrary
metadata or duplicate Product/Seller presentation in the meantime.

## Entry points

- `MarketplaceListingModule`
- `MarketplaceListingService`
- `MarketplaceListingReadPort`
- `MarketplaceListingCommandPort`
- `dto::*`
- `entities::*`

## Interactions

The module consumes `MarketplaceSellerReadPort`, selected `rustok-product-ports::ProductVariantIdentityReadPort`, and an
injected `TransactionalEventBus`. It owns no seller or product entities and declares
no cross-module database foreign keys. `rustok-marketplace` consumes its read
projections through a typed port. External consumers receive sealed listing lifecycle
contracts through Events and refresh owner state through
`MarketplaceListingReadPort`.

See [CRATE_API.md](CRATE_API.md) for public contracts, invariants, and capability bindings.
