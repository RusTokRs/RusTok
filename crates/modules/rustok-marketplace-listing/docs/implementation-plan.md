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
