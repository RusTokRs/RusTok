# `rustok-marketplace` Implementation Plan

## Scope

`rustok-marketplace` owns Marketplace family orchestration, root surfaces, and composition.

## Current state

Part of the Marketplace Family under `crates/modules/rustok-commerce/docs/implementation-plan.md`.
Status: `in_progress`.

## Published root financial contract (2026-12-24)

- `rustok-marketplace-ports` has no storage or owner runtime. Commerce accepts the explicitly selected root command provider and no longer constructs Marketplace orchestration itself. Native provider selection stays in the server composition root; financial-only builds do not enable Payout runtime registration.
- The mounted financial runtime requires a root command provider at construction rather than panicking later in reversal observers. An explicitly selected root override keeps the selected child capabilities and does not reuse stale observers.
- Reversal admission rejects malformed identities and line sets before selected calls. Balance, root and Commerce inbox share exact response validation: tenant/source/order/currency, line correlation and amounts, account directions, seller buckets, unique reversal references and one-to-one linked transaction postings. Original persisted lineage remains Balance-owned. Receipt replay is checked without re-assessing Commission; the reversal hash and existing transaction boundaries are unchanged.
- The public boundary preserves standard error kind, code and retryability, with safe public messages. Commerce retains legacy journal validation/invariant error codes. No new root receipt, payment dispatch or cross-owner transaction is introduced.
- Verification: 110 distinct scoped Rust tests passed, including three isolated PostgreSQL 16.13 cases (native exact commission posting + reversal replay, concurrent Payout scheduling, and mounted checkout compensation). A selected root returning only aggregate totals was refused by the real Commerce inbox before completion. 94 source regressions, pure Cargo graphs, strict root FBA layout and table guard passed. Locked server/SSR checks passed for Commerce financial only (7m20s including build lock wait) and full Marketplace financial (3m02s); Payout remains migration-only in the financial-only profile.

## Milestones

1. Domain core & command receipt ledger;
2. FBA port contracts & GraphQL transport;
3. Admin & storefront integration.

## Verification

- `cargo test -p rustok-marketplace`
- `cargo xtask module lint marketplace --fba` (profile-aware; passed). The legacy `module validate marketplace` command only reads stock `modules.toml` and does not resolve this optional profile; its publish-preview coverage remains open.

## Change rules

Changes must align with the unified Marketplace Family architecture in `crates/modules/rustok-commerce/docs/implementation-plan.md`.
