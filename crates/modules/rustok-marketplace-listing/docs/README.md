# `rustok-marketplace-listing` Documentation

## Purpose

`rustok-marketplace-listing` owns seller listing catalog, approval, and channel visibility within the RusToK Marketplace family.

## Scope

- Domain models and storage for seller listing catalog, approval, and channel visibility;
- Idempotent command ports and typed query boundaries;
- Transactional coordination with related marketplace bounded contexts.

## Integration

- Implements FBA ports consumed by `rustok-marketplace` and `rustok-commerce`;
- Coordinates via transactional events.

## Product publication and retained Listing identity

A Listing is the seller's commercial state, not a copy of Product publication.
Draft creation requires the exact Product/SKU identity. Fresh publication or
reactivation requires the selected Product editorial observation for the
saved Listing Channel and parent; an absent, inconsistent, hidden or missing
SKU cannot activate. Completed receipt replay is deliberately independent of
later Product state and is not a fresh eligibility result.

The administrative eligibility directory reads the current selected Product
once per bounded SKU/market/Channel cohort (128 listings, no truncated
success), correlates the observed parent on every retained listing, and
checks exact Seller identity and operational status. Product unpublication,
archival, Channel exclusion or hard deletion removes eligibility immediately
on a fresh read, without changing seller approval, terms, history or status.
A temporary Product withdrawal can be reversed by Product publication if the
same SKU and still-active Listing remain eligible. Hard-deleted identities
remain as history; no synthetic Listing event, FK on another owner, or
cross-database lock is installed. Buyer comparison still requires a fresh
complete Product-admitted candidate cohort before the Listing/Seller
intersection (no new serving route). Live observations do not reserve a
Product across owner commits.
Distinct fresh Listing receipts serialize terms and lifecycle transitions
on the native owner row (SQLite writes already hold the transaction writer
lock); no Product/Seller owner lock is manufactured.

## Verification

- `cargo test -p rustok-marketplace-listing`
- `cargo xtask module validate marketplace_listing`

## Related documents

- [Crate README](../README.md)
- [Implementation Plan](./implementation-plan.md)
- [Commerce Plan](../../rustok-commerce/docs/implementation-plan.md)
- [Marketplace listing evidence](../contracts/evidence/README.md)

### Public package

[Marketplace Listing ports](../ports/README.md) publishes storage-neutral DTOs, admin read/commands, buyer matching and the selected transaction-generic buyer observation interface. Native owner SQL, command receipts and events stay in this crate. Index validates exact observation scope and identity before applying any projection.
