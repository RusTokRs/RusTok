# `rustok-marketplace-listing` Implementation Plan

## Scope

`rustok-marketplace-listing` owns seller listing catalog, approval, and channel visibility.

## Current state

Part of the Marketplace Family under `crates/modules/rustok-commerce/docs/implementation-plan.md`.
Status: `in_progress`.

## Milestones

1. Domain core & command receipt ledger;
2. FBA port contracts & GraphQL transport;
3. Admin & storefront integration.

## Verification

- The [Listing → Index binding](../../../../docs/research/fluid-backend-architecture-unified-plan.md#marketplace-listing--index)
  has separate PostgreSQL publication and shadow-read evidence. It does not
  enable a storefront read or change the Listing business lifecycle.
- `cargo test -p rustok-marketplace-listing`
- `cargo xtask module validate marketplace_listing`

## Change rules

Changes must align with the unified Marketplace Family architecture in `crates/modules/rustok-commerce/docs/implementation-plan.md`.


### Exact Product SKU admission (2026-12-23)

Listing now uses the existing pure ProductVariantIdentityReadPort and its
exact response validator; no Product runtime dependency or full document
projection is required. Create checks one requested SKU and nonnil parent
within the admitted tenant. Fresh publish/reactivate additionally verifies
the same saved Product/SKU identities and exact Seller/tenant. Completed
receipt lookup short-circuits those owner reads. The selected read is not
a distributed lock or delete invalidation; buyer admission and retained
offers' deletion/unpublish policy remain separate. An external Product
provider without the identity capability cannot create/activate new listings.


### Product publication/withdrawal admission (2026-12-24)

Fresh activation and the mounted eligibility directory now consume the
optional `ProductVariantPublicationReadPort` from the selected Product
runtime. The owner returns exact tenant/SKU/parent/Channel identity and
editorial publication in one read; malformed response or absent authority
fails closed. Draft identity proof is retained separately. Listing
eligibility explains absent SKU, parent mismatch, unpublished/hidden Product
and unavailable Product independently of Seller/terms; the same exact
Product scope is read once for the bounded cohort. Activation checks the
stored seller, Product, SKU, market and Channel again inside the Listing
receipt transaction under the Listing owner row lock. All fresh terms and
lifecycle transitions share this lock so competing receipt keys cannot both
commit a one-time transition. Product publication observations are not distributed
locks. The Listing is retained as seller-controlled commercial history;
no fabricated event or automatic reactivation command is introduced,
and the existing buyer comparison still requires its Product-admitted cohort.
The native PostgreSQL 16.13 lifecycle regression executes real Product
unpublish, SKU deletion, Product deletion and final Outbox rollback; Listing
draft creation, publication, invalid reactivation, receipt replay, missing/
malformed providers, Channel exclusion and buyer candidate admission. Two
contending Listing publish transactions wait on the same native row and only
one emits a publication event. Two-store Marketplace/Index comparison and
owner buyer-scope regression also passed. 552 ordinary Rust cases + 3 real
PostgreSQL cases, 207 source-contract cases plus the Rust FFA source guard.
Locked server with `mod-marketplace_listing` and native SSR cargo-check
passed (5m25s). Product ports graphs remain ORM-free in base, grpc-client
and presentation. No Product runtime in Listing normal/build graph. The
external Product deployment must explicitly provide the new publication
port: no gRPC operation for that capability is added here, so fresh activation
fails closed until selected. No cross-database atomicity or new serving
cutover is claimed. Seller now has its separate portable package; Listing uses selected public read/operational and borrowed native buyer revision ports. No Seller runtime remains in Listing normal/build graphs. PostgreSQL two-store evidence includes absent and malformed Seller proof rejection and retained source locks.

### Public contract publication (2026-12-24)

The canonical [Listing ports package](../ports/Cargo.toml) contains read/command DTOs, the selected runtime handle, buyer matching and transaction-generic buyer offer observations. Marketplace and the native Admin SSR adapter import only this package; GraphQL remains the owner transport. Distribution selects a Listing native observation provider with its explicitly composed Seller participant; exact tenant, seller, market, channel, listing and candidate facts are verified before Index writes or comparisons. The native PostgreSQL locks remain in the owner and caller transaction; no new serving route or remote transaction capability is claimed.

Evidence: 135 ordinary Rust tests and three disposable PostgreSQL 16.13 cases passed (Product/Listing dependent lifecycle, exact buyer scope and separate-store Index/Commerce comparison). The comparison rejects missing Listing authority, substituted Listing tenant or Product, missing or substituted Seller revision, and retains owner locks. 54 Marketplace source-mutation tests and five standalone Rust source guards passed; pure, root, SSR and migration-only Cargo graphs, profile-aware strict layout and canonical inventory passed. Locked opt-in Marketplace server and SSR cargo check passed.
