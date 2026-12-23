# rustok-product-relations / CRATE_API

## Portable owner boundary

`rustok-product-relations-ports` publishes `ProductRelationsReadPort` for the
list and recommendation projection, and `ProductRelationsWritePort` for
receipt-bound create/update/delete/reorder. Native `ProductRelationsPort`
remains an owner SDK compatibility surface; Commerce selects the public
owner through host composition. Request context, typed errors and original
receipt results are preserved. Recommendation target Product and optional
Pricing evidence come from selected providers, not private foreign SQL.

## Role

`rustok-product-relations` owns directed merchandising associations between catalog products:
cross-sells, up-sells, related products, accessories, alternatives, and tenant-defined custom
relationships.

Persistence entities are **crate-private**. Consumers interact exclusively through owner DTOs,
services, or the application port. Direct cross-crate SeaORM table access is forbidden.

## Public surface

Deliberate public modules and exports:

- `dto` — owner command, input, and response data contracts:
  - `ProductRelationDto`
  - `CreateProductRelationInput`, `UpdateProductRelationInput`, `ReorderProductRelationsInput`
  - `RelationType`, `MAX_RELATION_TYPE_LEN`
- `error` — owner error contract:
  - `ProductRelationError`, `ProductRelationResult`
- `ports` — cross-boundary application port:
  - `ProductRelationsPort`
- `services` — domain use cases, pessimistic concurrency, and durable receipts:
  - `ProductRelationService`
  - `ProductRelationCommandContext`, `ProductRelationCommandError`, `relation_command_error`
  - Constants: `PRODUCT_RELATION_OWNER_SLUG`, `CREATE_RELATION_OPERATION`,
    `UPDATE_RELATION_OPERATION`, `DELETE_RELATION_OPERATION`, `REORDER_RELATIONS_OPERATION`
- `module` — platform module lifecycle and migration source:
  - `ProductRelationsModule`
- Ingress idempotency:
  - `scoped_caller_idempotency_key`, `RELATION_CALLER_IDEMPOTENCY_NAMESPACE`

`entities` and `migrations` are crate-private.

## Primary entry points

- [`ProductRelationsPort`](src/ports/mod.rs): Primary trait for reading and mutating product relations.
- [`ProductRelationService`](src/services/relation_service.rs): Domain application service.
- [`ProductRelationsModule`](src/module.rs): RusToK platform module and migration registration.
- [`scoped_caller_idempotency_key`](src/services/receipts.rs): Derives stable owner receipt identity for ingress callers.

## Multi-Database and Storage Invariants

1. **Dual database support**: All migrations support both PostgreSQL and SQLite. Foreign keys cascade deletions cleanly on both database backends.
2. **Schema sovereignty**: Relations consumes selected ProductStructuralReferencePort (source lock and nonlocking target proof) over the owner transaction, not direct Product SQL or runtime. The module does not alter tables owned by other domain modules (such as `products`). Foreign keys reference canonical tenant consistency keys (`uq_products_tenant_id`) without duplicating schema definitions.

## Ordering and reordering contract

1. **Zero-based contiguous ordering**: Positions within a `(tenant_id, product_id, relation_type)`
   group are contiguous integers `0..N` without gaps.
2. **Atomic insertion**: When inserting with an explicit position, higher positions are shifted up.
   When position is omitted, the relation is appended at position `N`.
3. **Atomic deletion**: When deleting a relation, subsequent items are shifted down to fill the gap.
4. **Complete permutation on reorder**: A reorder request must contain every relation ID in the group
   exactly once. Partial or duplicate reorders are rejected as `IncompleteReorder` or
   `DuplicateRelationInReorder`.

## Concurrency and locking contract

1. **Source-group serialization**: Every Relation write acquires the source Product lock before
   reading or mutating its ordered relation group. PostgreSQL uses `FOR NO KEY UPDATE`, which
   remains compatible with the target Product's foreign-key key-share lock; SQLite acquires its
   transaction writer lock.
2. **Target integrity**: Relation creation validates that the target Product exists in the caller's
   tenant and transaction. Tenant-coupled database foreign keys enforce the persisted source and
   target references. The target Product is not separately row-locked because Relation writes do
   not mutate its state.
3. **TOCTOU mitigation**: Update and delete first discover the source Product, acquire its lock,
   then reload the Relation inside the same transaction. A concurrent delete that wins the source
   lock is therefore observed as `NotFound`, not as a mutation of a stale row.

## Idempotency and receipts contract

1. Every write mutation (`create`, `update`, `delete`, `reorder`) accepts a caller-supplied
   idempotency key.
2. The owner completes a durable receipt in the outbox ledger inside the same database transaction.
3. Subsequent requests with the same key replay the stored result, rejecting mismatched payloads
   as conflicts.

## Platform Capability Bindings

- **rustok-outbox**: Idempotency receipts and durable command completion ledger
- **rustok-tenant**: Multi-tenant isolation (`TenantId`) across all relation queries and row locks

## Domain Collaborations

- **rustok-product**: Validates the target Product in the same tenant-scoped transaction and provides the source-Product serialization lock; tenant-coupled foreign keys enforce persisted source/target integrity.

## Minimum Contract Set

### Input DTOs/Commands
- `CreateProductRelationInput` specifies target product ID, relation type, optional metadata, and position.
- `UpdateProductRelationInput` specifies updated metadata and optional position.
- `ReorderProductRelationsInput` provides the full ordered slice of relation UUIDs for the group.

### Domain Invariants
- Self-relations (`product_id == related_product_id`) are rejected.
- Live public relation positions within a `(tenant_id, product_id, relation_type)` group remain zero-based contiguous integers (`0..N`). Native target FK deletion may leave sparse storage sort keys; reads derive the logical ordinal and ordered writes compact the group.
- Relation mutations serialize on the source Product before changing its ordered group; target Product existence is checked in-transaction and tenant-coupled foreign keys enforce target integrity without a second target-row lock.
- Target products must exist within the caller tenant scope; cross-tenant references are strictly forbidden.

### Events / Outbox Side Effects
- Mutating commands record durable idempotency receipts in the shared owner-operation ledger.
- Relations mutations do not emit external streaming events directly; state updates commit atomically with receipts.

### Errors / Failure Codes
- `ProductRelationError::SelfRelation` indicates forbidden self-referencing links.
- `ProductRelationError::IncompleteReorder` and `DuplicateRelationInReorder` enforce complete group permutation.
- `ProductRelationError::Conflict` signals concurrent race or duplicate association violation.
- `ProductRelationError::NotFound` identifies missing relation records.

## Storefront read projection

`storefront::read_related_products` receives an admitted storefront context and
the deployment-selected Product read port. The compatibility query only reads Related.
`storefront::read_product_recommendations` reads Related and Accessory in a single
two-second budget, with at most 12 candidates and eight public cards per group and
up to four concurrent target reads shared by both groups. Each group keeps its
own order. Candidate edges for both groups come from one Relations statement snapshot;
Product admission is a separate owner read. A target authored in both groups is
read once. Product admits the source
and each target; relation metadata, costs and unpublished records never enter
this projection. A failed owner call propagates a typed error, not a fabricated
or unscoped fallback. Commerce GraphQL exposes the projection as
`storefrontProductRecommendations(productId:, locale:)` and keeps the Related-only
`storefrontRelatedProducts(productId:, locale:)` without weakening the private
administration query. Native SSR and GraphQL resolve an optional public image
through the existing Product and Media presentation contract.

The grouped recommendations query accepts optional `currencyCode`. Pricing quotes use the selected public `rustok-pricing-ports::PricingReadPort` with no Pricing owner runtime dependency. When Pricing
is enabled for the effective tenant and current channel, an explicit currency
can add a `priceFrom` observation at quantity one. A minimum is shown only if
every sellable variant admitted by Product has an effective price in the
same Pricing snapshot. The amount and compare-at values come from the winning
variant in that snapshot. An absent price on any sellable variant leaves that
card visible without `priceFrom`; it does not hide valid prices on other cards.
There is no fallback to legacy Product prices or another currency.

On the Product page, changing the display currency refreshes the optional
recommendation price observation without resetting the selected SKU, quantity
or Cart. Cards and their merchant-defined ordering remain intact; a quote in
the old currency leaves the screen immediately. A response must match the
current Product and currency selection before its amounts can be displayed.
The selected currency is used in recommendation links; clearing it removes
prices and the currency from those links. An inferred buyer currency is not an
explicit recommendation-price selection.
