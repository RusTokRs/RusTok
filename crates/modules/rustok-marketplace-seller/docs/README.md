# `rustok-marketplace-seller` Documentation

## Translation journal ordering

The translation change feed uses tenant-local commit positions on PostgreSQL.
SQLite already serializes writes and still uses its existing row sequence.
Legacy `v1` checkpoints replay the retained journal.

Apply `m20261209_000007_order_seller_translation_change_commits` before deploying
the new reader. The PostgreSQL migration locks and backfills the journal;
allow for blocked writes during that step. Drain old inventory workers
before the new reader persists a checkpoint.

## Purpose

`rustok-marketplace-seller` owns seller management, membership, and store bindings within the RusToK Marketplace family.

## Scope

- Domain models and storage for seller management, membership, and store bindings;
- Idempotent command ports and typed query boundaries;
- Transactional coordination with related marketplace bounded contexts.

## Integration

- Implements FBA ports consumed by `rustok-marketplace` and `rustok-commerce`;
- Seller commands and Translation apply publish through the host-selected
  Events writer in their owner transaction. Both admin transports use the
  host-composed seller ports.

The concrete public declarations live in
[Marketplace Seller ports](../ports/README.md). Native Seller
implementation, owner receipts, translations and events stay in this crate.
Listing/Index require an explicit selected native transaction revision
participant; an absent or substituted proof cannot publish or match offers.

## Verification

- `cargo test -p rustok-marketplace-seller`
- `cargo xtask module validate marketplace_seller`

## Related documents

- [Crate README](../README.md)
- [Implementation Plan](./implementation-plan.md)
- [Commerce Plan](../../rustok-commerce/docs/implementation-plan.md)
