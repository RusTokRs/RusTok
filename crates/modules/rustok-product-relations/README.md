# rustok-product-relations

Merchandising Product associations for cross-sells, up-sells, related Products, accessories, alternatives, and custom relationship types.

## Responsibilities

- Maintain directed Product associations in the `product_relations` table.
- Enforce tenant isolation, tenant-coupled Product references, no self-references, and unique source/target/type pairs.
- Maintain one complete, contiguous ordering per `(tenant_id, product_id, relation_type)`: positions are non-negative and unique, and a reorder request must list every relation in the group exactly once.
- Complete durable owner receipts in the same transaction as create, update, delete, and reorder commands, replaying their stored result for the same tenant-scoped caller key. Native FFA and Commerce GraphQL derive that owner key through the exported Relation scoping function.
- Provide indexed source-product and reverse-target lookup.

Product Relation mutations currently complete in the owner transaction with a durable command receipt. Future lifecycle publication requires a registered `rustok-events` contract for a named external consumer.

## Interactions

- **`rustok-product-ports`**: The selected native structural proof supplies source Product serialization and exact target identity inside the Relations transaction. The owner keeps the source-lock/reload order and FK checks, with no Product runtime import. Storefront Product reads likewise use pure ports; Pricing quote uses the existing selected public `rustok-pricing-ports::PricingReadPort`; no Pricing runtime import.
- **`rustok-outbox-storage`**: Provides the shared SQL receipt ledger for every Relation write command.
- **`rustok-commerce`**: Exposes relations through GraphQL queries and mutations.

## Entry points

- [`rustok-product-relations-ports`](ports/README.md): canonical portable selected-owner read/recommendation and receipt-bound write contracts for backend consumers.
- [`ProductRelationsPort`](src/ports/mod.rs): native owner SDK compatibility; not the mounted Commerce owner selection.
- [`ProductRelationService`](src/services/relation_service.rs): Domain service orchestrating validation, persistence, and ordering normalization.
- [`ProductRelationsModule`](src/module.rs): Platform module registration and migration provider.

For the formal Rust API contract and guarantees, see [`CRATE_API.md`](CRATE_API.md).
For detailed architecture and implementation notes, see [`docs/`](docs/).

### Storefront related products

The Product detail embeds this module’s storefront presentation on Next.js and
Leptos. It shows the directed **Accessory** and **Related** groups authored in Product Relations,
each in its own saved order. Both candidate groups are selected from one Relations
snapshot. Only Product-authorized public records for the current
tenant, locale and channel qualify. The block does not depend on Cart and is
hidden when the module is disabled or there are no visible links.

The manifest classifies the standalone routes as admin-only. The storefront
surface is an inline Product-detail slot, declared as `storefront_support`
rather than a standalone public route.

The grouped recommendations query accepts optional `currencyCode`. When Pricing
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
