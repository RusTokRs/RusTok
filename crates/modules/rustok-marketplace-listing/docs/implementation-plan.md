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
