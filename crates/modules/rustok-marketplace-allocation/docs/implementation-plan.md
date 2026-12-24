# `rustok-marketplace-allocation` Implementation Plan

## Scope

`rustok-marketplace-allocation` owns multi-seller order allocation and line assignment.

## Current state

Part of the Marketplace Family under `crates/modules/rustok-commerce/docs/implementation-plan.md`.
Status: `in_progress`.

## Milestones

1. Domain core & command receipt ledger;
2. FBA port contracts & GraphQL transport;
3. Admin & storefront integration.

## Verification

- `cargo test -p rustok-marketplace-allocation`
- `cargo xtask module validate marketplace_allocation`

## Change rules

Changes must align with the unified Marketplace Family architecture in `crates/modules/rustok-commerce/docs/implementation-plan.md`.

### Public contract migration (2026-12-24)

The [Allocation public package](../ports/Cargo.toml) owns the canonical DTOs and read/command declarations. The process composes one selected Allocation runtime and passes its reader to Commission; Balance takes a selected Commission reader, not an Allocation factory. Marketplace directory and Commerce checkout import the public package. Mounted HTTP and GraphQL checkout use the same selected financial chain instead of creating three local services; historical receipts remain owner-bound. Commission checks exact tenant/order, unique allocation/line identities and consistent minor-unit economics before a fresh assessment receipt. Module registration and migrations stay at their composition roots. Commission and Ledger contract publication remain separate work.

Verification: 104 scoped ordinary Rust tests and two disposable PostgreSQL 16.13 cases passed. The selected Allocation port test raced identical requests on separate native connections, verified one receipt and two allocations, tenant isolation and rollback of a conflicting key. Mounted guest checkout compensation still rolls back and retries under the financial feature. Commission rejects foreign/nil identity, duplicate order lines, mixed currency, malformed and overflowing minor units; the same receipt key can be retried with corrected selected facts. 70 Marketplace source mutation cases, financial capability and staged-checkout source guards, canonical table, strict layout and normal/build Cargo graph checks passed. Locked full server + SSR check with commerce-marketplace-financial and mod-marketplace passed. The unrelated storefront channel denial envelope marker in the broad error-safety source verifier was already absent on the starting main.
