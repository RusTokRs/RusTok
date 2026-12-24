# `rustok-marketplace-seller` Implementation Plan

## Scope

`rustok-marketplace-seller` owns seller management, membership, and store bindings.

## Current state

Part of the Marketplace Family under `crates/modules/rustok-commerce/docs/implementation-plan.md`.
Status: `in_progress`.

## Milestones

1. Domain core & command receipt ledger;
2. FBA port contracts & GraphQL transport;
3. Admin & storefront integration.

## Verification

- `cargo test -p rustok-marketplace-seller`
- `cargo xtask module validate marketplace_seller`

## Change rules

Changes must align with the unified Marketplace Family architecture in `crates/modules/rustok-commerce/docs/implementation-plan.md`.


### Portable Marketplace Seller contracts (2026-12-24)

Seller publishes its existing DTOs, administrative read/command and event
timeline, operational-state observation and generic borrowed-transaction
buyer revision proof in [marketplace-seller-ports](../ports/Cargo.toml).
Seller retains ORM, SQL, localized copy, receipt execution and events.
Listing and Marketplace root import the pure package; Seller Admin native SSR
selects the same pure runtime handle and does not load the owner crate.
Listing no longer calls the owner's native factory or SQL helper. The host
passes the selected revision participant into Distribution publication,
shadow and combined Index comparison; the result must prove exact tenant,
Seller and bounded positive revision, even on an inactive observation.
The real Seller PostgreSQL adapter validates the persistent current schema
and holds the row lock in the caller's transaction. No remote transaction or
new buyer route is implied. The selected host Seller read binding is reused
by Listing rather than re-reading a separate server-cached runtime.
The FBA layout lint now discovers profile-only native owners without
changing the selected module manifest; five tool cases passed and the
reviewed inventory is 25/32 strict. Full Marketplace server and SSR
cargo-check passed (3m01s). 149 normal Rust cases and three PostgreSQL 16.13
cases: Product/Listing dependent lifecycle, Seller/Listing owner buyer scope
and the two-store combined Marketplace/Index comparison including missing,
foreign and overflow Seller revision proofs. 225 source mutation cases plus
five Rust source guards passed. Pure Seller ports omit ORM/Core; Listing,
Marketplace root and Seller SSR normal/build graphs omit Seller runtime.
The schema-only Seller profile does not select ports. Reviewed inventory:
69 public / 48 runtime. No distributed transaction, remote transport or
buyer serving cutover claimed.
