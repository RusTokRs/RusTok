# Product Relations Module Documentation

This document describes the runtime contract, boundaries, and architecture of the `rustok-product-relations` module.

## Purpose

The module holds directed merchandising associations between catalog Products:

- **Cross-sell**: complementary products commonly bought together.
- **Up-sell**: premium or upgraded alternatives.
- **Related**: relevant products within or across taxonomy categories.
- **Accessory**: compatible components or attachments.
- **Alternative**: direct substitutes if a Product is out of stock.

It keeps the core `rustok-product` domain focused while providing indexed, ordered association queries.

## Responsibility Zone

The module boundary strictly owns:

- Persistence and migrations for `product_relations`.
- Tenant isolation and tenant-coupled foreign keys to source and target Products.
- Constraint enforcement: no self-relations, one source/target/type pair, and one position per source/type group.
- Complete ordering and reordering within a relation type. Persisted sort keys are unique and non-negative; native target deletion can leave gaps. Public live ordinals are dense; reorder input must contain the complete group exactly once.
- Durable owner receipts for create, update, delete, and reorder. The command response is stored in the same local transaction as the relation mutation and replays for the same tenant-scoped caller key.

Product Relation mutations currently complete in the owner transaction with a durable command receipt. The current recommendation surface reads live Relations candidates and validates each source and target via the selected Product public reader; it does not consume a materialized Relations Index or Search projection. Unpublication hides the card but preserves merchandising configuration. Future lifecycle publication requires a registered `rustok-events` contract for a named external consumer.

## Integration

- **`rustok-product`**: The native catalog reference API validates the target and locks
  the source Product inside the Relation write transaction. Create, update, delete,
  and reorder share the lock. PostgreSQL uses `FOR NO KEY UPDATE` so reciprocal
  inserts can still take the foreign-key locks. SQLite acquires its write lock.
- **`rustok-outbox-storage`**: Supplies the shared SQL receipt ledger for all Relation writes.
- **`rustok-commerce`**: Exposes relations via `productRelations`, `addProductRelation`, `removeProductRelation`, and `reorderProductRelations`; every mutation carries a required idempotency key.
- **`rustok-product-relations-admin`**: Provides the dedicated Leptos FFA administration package.

## Verification

- Module unit tests: `cargo test -p rustok-product-relations` (self-relation rejection, Product lock fixture, uniqueness, CRUD, complete ordering, and reorder validation).
- GraphQL surface tests: `cargo test -p rustok-commerce --test graphql_surface_regression`.
- Admin UI test suite: `cargo test -p rustok-product-relations-admin`.
- Manifest validation: `cargo xtask validate-manifest`.

## Related Documentation

- [`README.md`](../README.md): Root crate overview and entry points.
- [`implementation-plan.md`](implementation-plan.md): FFA/FBA status, invariants, and roadmap.
- [Product Catalog Documentation](../../rustok-product/docs/README.md).
