# `rustok-marketplace-payout` Implementation Plan

## Scope

`rustok-marketplace-payout` owns seller payouts, banking details, and disbursement processing.

## Current state

Part of the Marketplace Family under `crates/modules/rustok-commerce/docs/implementation-plan.md`.
Status: `in_progress`.

## Published contract and scheduling admission (2026-12-24)

- `rustok-marketplace-payout-ports` is storage-free; Marketplace directories consume the selected Payout read port and verify tenant, request identity, items, totals and page bounds. Native Payout selection uses the same host-selected Balance read capability, both with and without Commerce financial enabled.
- The selected Balance exact-ID read is bounded to 500 unique IDs. Payout refuses missing, foreign, duplicate, extra or malformed observations before receipt admission. Stored receipt replay stays provider-free and verifies exact normalized request identity.
- Scheduling remains an atomic assignment, not payment or available-bucket hold. Balance remains the authority for admission of an actual hold/settlement; do not add dispatch or a stale available balance check to this slice.
- Verification: 107 distinct scoped Rust tests passed, including isolated PostgreSQL 16.13 competing payout assignments through the real Balance port, ledger replay and checkout compensation. Different keys competing for overlapping IDs leave exactly one batch, its two items and one receipt. Replay verifies the exact saved set without consulting Ledger; timestamp comparison respects PostgreSQL microsecond precision while request hashing is unchanged. 94 source regression cases, exact Cargo inventory, strict Payout layout and staged architecture gate passed. Locked native server/SSR checks passed with both full Marketplace + Commerce financial (7m49s including lock wait) and Marketplace without Commerce financial (4m24s).

## Milestones

1. Domain core & command receipt ledger;
2. FBA port contracts & GraphQL transport;
3. Admin & storefront integration.

## Verification

- `cargo test -p rustok-marketplace-payout`
- `cargo xtask module validate marketplace_payout`

## Change rules

Changes must align with the unified Marketplace Family architecture in `crates/modules/rustok-commerce/docs/implementation-plan.md`.
