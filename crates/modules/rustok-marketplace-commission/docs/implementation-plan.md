# `rustok-marketplace-commission` Implementation Plan

## Scope

`rustok-marketplace-commission` owns commission calculation, rate rules, and fee assignment.

## Current state

Part of the Marketplace Family under `crates/modules/rustok-commerce/docs/implementation-plan.md`.
Status: `in_progress`.

## Milestones

1. Domain core & command receipt ledger;
2. FBA port contracts & GraphQL transport;
3. Admin & storefront integration.

## Verification

- `cargo test -p rustok-marketplace-commission`
- `cargo xtask module validate marketplace_commission`

## Change rules

Changes must align with the unified Marketplace Family architecture in `crates/modules/rustok-commerce/docs/implementation-plan.md`.

### Public contract migration (2026-12-24)

The [portable Commission package](../ports/Cargo.toml) owns DTOs, read/command ports, a host-selected carrier and assessment-response validation. Balance, Marketplace and Commerce consume the pure package; the owner retains rule calculation and receipt-bound persistence. The server selects the Commission read/command pair together with Allocation and Ledger, preserving a host override rather than recreating Commission inside consumers. Balance and financial orchestration verify tenant/order and unique line/allocation/assessment IDs, active status, rule revision and checked aggregate minor units. Checkout correlates the returned allocation to the immutable order-line request and each assessment to the exact returned allocation before writing its economics checkpoint. Ledger contract publication and exact posting receipt reconciliation remain separate.

Verification: 102 scoped ordinary Rust tests plus two disposable PostgreSQL 16.13 scenarios passed. Selected Commission commands raced the same receipt key on separate native connections, retained one assessment batch, replayed before Allocation IO and refused foreign-tenant reads; mounted guest checkout compensation rolled back and retried. Pure batch tests refuse duplicate line/allocation, overflow, invalid rule/status and separately substituted totals. Balance refuses a bad selected assessment before any receipt/entry and accepts corrected retry; Marketplace does not call Ledger when Commission identity or totals are unverified; checkout refuses seller and allocation amount substitutions even when aggregate totals agree. 94 Marketplace source mutation tests, financial and staged-checkout source guards, Cargo graph/table/strict layout and docs verification passed. Locked full financial Marketplace server and SSR cargo check passed. The older broad ecommerce guard still expects a storefront Channel denial message absent before this change.
