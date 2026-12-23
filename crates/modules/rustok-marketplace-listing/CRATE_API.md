# rustok-marketplace-listing / CRATE_API

## Role

`rustok-marketplace-listing` is the canonical owner for seller listing identity, versioned commercial terms, approval workflows, operational lifecycle states, and deterministic eligibility projections for the Marketplace Family.
It links seller organizations to master product variants while enforcing commercial references and immutable term revisions.

## Public surface

### Primary Public Types

- `MarketplaceListingModule`: Native module struct implementing `RusToKModule` and `MigrationSource`.
- `MarketplaceListingService`: Core domain service managing listings, terms, and approval workflows.
- `MarketplaceListingRuntime`: Dependency injection carrier providing read and command ports.
- `MarketplaceListingReadPort`, `MarketplaceListingCommandPort`: Typed interface contracts for read queries and mutations.
- `MarketplaceListingPorts`: Aggregate trait bundling administrative listing ports.
- `MarketplaceBuyerSellerMatchPort` and `MarketplaceBuyerSellerMatcher`: separate native buyer read and explicit composition for one seller against an already buyer-visible set of Product/Variant pairs.
- `MarketplaceListingStatus`: Operational lifecycle state (`Draft`, `Active`, `Suspended`, `Archived`).
- `MarketplaceListingApprovalStatus`: Moderation review status (`Draft`, `Submitted`, `InReview`, `Approved`, `Rejected`).
- `MarketplaceListingResponse`, `MarketplaceListingTermsResponse`, `MarketplaceListingEventResponse`: DTO responses.
- `MarketplaceListingEligibilityProjection`: Evaluation projection indicating whether a listing is eligible for customer purchase.
- `CreateMarketplaceListingInput`, `UpdateMarketplaceListingTermsInput`: Listing mutation commands.
- `ReviewMarketplaceListingInput`, `SuspendMarketplaceListingInput`: Moderation and lifecycle management commands.
- `ListMarketplaceListingsInput`, `ReadMarketplaceListingRequest`, `MarketplaceListingEligibilityRequest`: Query requests.
- `MarketplaceListingError`, `MarketplaceListingResult`: Domain error types and result aliases.

### Buyer seller filter

`match_buyer_seller_offers` accepts a complete batch of up to 128 distinct
Variant identities for one tenant, seller, canonical market and selected
channel. The channel must match the trusted service context and the
context must carry `BUYER_SELLER_MATCH_CLAIM` plus a deadline. The host
must first prove buyer visibility and current Product ownership for the
whole candidate set; applying this read only after paginating a larger
unfiltered catalog cannot establish exact seller counts or ordering.

Listing uses the exact current terms version and requires publication,
approval, active status, and nonempty price and inventory references.
Seller operational state is read once for the selected seller when there
are otherwise matching offers, through the narrow Seller-owned port. No
seller translation or administrative profile is read. Confirmed inactive or missing sellers give no
matches; owner failures or inconsistent identities are not empty results.
The port returns only listing identity, requested candidate, seller and
terms version, in candidate order. It does not quote a price, check stock
quantities, select a winning offer or expose private terms. Listing and
Seller reads can have separate storage; this does not certify a shared
transactional snapshot. No public/admin route is added or switched.

### Shadow offer publication source

`buyer_offer_source::lock_buyer_offers` requires a dedicated
`BUYER_OFFER_PUBLISH_CLAIM` and up to 128 retained listing IDs in one seller,
market and channel. Listing and Seller must share the selected native PostgreSQL
owner transaction. Each owns a revision initialized at 1: Listing advances on
eligibility transitions/current terms changes, Seller on operational status
changes. The revisions are read under row locks and their sum advances on either
change. Terms are append-only through Listing commands. Archival/withdrawal is
retained and produces a tombstone; missing or unverifiable rows reject the
whole batch. No private references or seller profile fields are projected.
For read comparison, `buyer_offer_source::lock_buyer_offer_candidates` uses
the buyer match claim and the complete, Product-admitted Variant batch, not
a caller's list of already-matched listings. It includes retained inactive
listings and distinguishes missing listings in the selected snapshot from
missing current terms or unverifiable Seller state. Listing rejects a
transaction that is not PostgreSQL repeatable-read or serializable, or cannot
acquire locks because it is read-only. The caller keeps that transaction
open for the whole verification. The explicit Distribution adapter maps
retained identities, revisions and tombstones; Index persists each batch
and verifies the exact current rows, payloads and receipts before the
adapter returns matches. This is not a storefront route or
a substitute for Product visibility, Pricing or Inventory.

## Platform Capability Bindings

- **RusToK Module Registration**: Implements `RusToKModule` with slug `"marketplace_listing"`, declaring dependencies on `"marketplace_seller"` and `"product"`, and registering permissions for listing creation, reads, updates, listing, management, publishing, and moderation.
- **Migration Source**: Implements `MigrationSource` registering database schema migrations for listing headers, versioned terms, command receipts, and audit events.
- **Transactional Events**: Publishes listing lifecycle events (`MarketplaceListingCreated`, `MarketplaceListingTermsUpdated`, `MarketplaceListingSubmitted`, `MarketplaceListingReviewed`, `MarketplaceListingSuspended`, `MarketplaceListingReactivated`, `MarketplaceListingArchived`).

## Domain Collaborations

- **`rustok-marketplace-seller`**: Consumes `MarketplaceSellerReadPort` to ensure sellers exist and are active prior to listing creation or activation.
- **`rustok-product-ports`**: Consumes selected exact SKU identity proof and validates tenant, SKU and nonnil parent before create. Fresh publish/reactivate must match the saved Product/SKU pair. Replay precedes owner IO; missing proof refuses new publication rather than querying local Product. Seller runtime remains separate.
- **`rustok-marketplace`**: Provides eligibility projections and listing details for multi-seller order workflows.
- **Events** publishes listing domain events atomically with persistence mutations.

## Minimum Contract Set

### Input DTOs/Commands

- `CreateMarketplaceListingInput`: `seller_id`, `product_id`, `variant_id`, `seller_sku`, `market_slug`, `channel_slug`, `currency`, `price_amount`, `compare_at_amount`, `metadata`.
- `UpdateMarketplaceListingTermsInput`: `listing_id`, `seller_sku`, `currency`, `price_amount`, `compare_at_amount`, `metadata`.
- `ReviewMarketplaceListingInput`: `listing_id`, `approved`, `review_note`.
- `SuspendMarketplaceListingInput`: `listing_id`, `reason`.
- `ListMarketplaceListingsInput`: `seller_id`, `product_id`, `status`, `approval_status`, `page`, `per_page`.
- `MarketplaceListingEligibilityRequest`: `master_variant_id`, `market_slug`, `channel_slug` (administrative inspection).

### Domain Invariants

- **Listing Uniqueness**: One listing identity per tenant, seller, master variant, market, and channel scope.
- **Seller SKU Uniqueness**: Seller SKU is unique within the owning seller organization.
- **Immutable Term Versions**: Price and commercial references are recorded in append-only terms versions; updates create new revisions rather than mutating historical terms in place.
- **Deterministic Eligibility**: Eligibility projections evaluate seller operational status, listing approval, and lifecycle status with explicit reason codes.
- **Idempotent Command Receipts**: Mutating commands persist SHA-256 idempotency receipts with saved responses in the same transaction.

### Events / Outbox Side Effects

- `MarketplaceListingCreated`: Emitted upon new listing registration.
- `MarketplaceListingTermsUpdated`: Emitted when a new version of commercial terms is committed.
- `MarketplaceListingSubmitted`: Emitted when submitted for administrative moderation.
- `MarketplaceListingReviewed`: Emitted upon approval or rejection.
- `MarketplaceListingSuspended` / `MarketplaceListingReactivated`: Emitted on lifecycle status shifts.
- `MarketplaceListingArchived`: Emitted upon permanent retirement of a listing.

### Errors / Failure Codes

- `MarketplaceListingError::NotFound`: Listing or referenced entity does not exist.
- `MarketplaceListingError::Conflict`: Duplicate listing for variant or duplicate seller SKU.
- `MarketplaceListingError::InvalidState`: State transition not permitted from current lifecycle state.
- `MarketplaceListingError::Validation`: Input payload failed schema or business validation constraints.
- `MarketplaceListingError::SellerInactive`: Owning seller is suspended or not in active state.
- `MarketplaceListingError::Database`: Underlying persistence error wrapped cleanly.

