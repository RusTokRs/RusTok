# Inventory and Taxonomy storage sovereignty and Product port decoupling

- Date: 2026-11-11
- Decision status: Accepted
- Implementation status: In progress
- Owners: rustok-product, rustok-inventory, rustok-taxonomy
- Extends: [2026-09-18-canonical-native-module-reference-contract.md](./2026-09-18-canonical-native-module-reference-contract.md), [2026-11-05-pricing-entity-sovereignty-and-product-decoupling.md](./2026-11-05-pricing-entity-sovereignty-and-product-decoupling.md)
- Supersedes: None
- Superseded by: [Native Taxonomy composition](./2026-11-25-taxonomy-native-composition.md) for Taxonomy adapter placement and its runtime dependency

## Context

Following the successful decoupling of `rustok-pricing` from `rustok-product` (ADR `2026-11-05-pricing-entity-sovereignty-and-product-decoupling.md`), an architectural isolation audit of `rustok-product` revealed that Product remains tightly coupled to `rustok-inventory` and `rustok-taxonomy`:

1. **Direct Inventory SQL & Service Coupling**:
   - `projection.rs` directly invokes `rustok_inventory::BootstrapService::load_available_quantities(conn, &variant_ids)` during storefront and catalog projection assembly.
   - `helpers.rs` and `storefront_http_read_port.rs` import public channel visibility functions directly from `rustok-inventory`.
   - `inventory.rs` places `EmbeddedInventoryBootstrapAdapter` inside `rustok-product`, invoking `rustok_inventory::BootstrapService` inside write transactions.
   - `commands.rs` and `error.rs` import `rustok_inventory::CatalogDeletionBlocker` and `QuantityWriteBlocker`.
   - `rustok-product` declares a mandatory Cargo dependency on `rustok-inventory`.

2. **Direct Taxonomy SQL & Transaction Coupling**:
   - `tags.rs` directly calls `TaxonomyService::new(self.db.clone()).resolve_term_names(...)`, querying foreign taxonomy tables.
   - `categories.rs` directly executes `sync_created_category_to_taxonomy_in_tx(&txn, ...)` within the Product category write transaction.
   - `rustok-product` declares a mandatory Cargo dependency on `rustok-taxonomy`.

3. **Impact on Fluid Backend Architecture (FBA) & Microservice Extraction**:
   - The standalone service daemon `rustok-product-catalog-service` cannot start or execute catalog read/write operations against an isolated database schema containing only `products`, `product_variants`, and `sys_events`.
   - When queries execute, missing `inventory_levels` or `taxonomy_terms` tables cause fatal SQL failures.
   - This violates `AGENTS.md` §5 (module sovereignty, zero cross-module private table reads, no shadow/coupled dependencies).

## Decision

Mirror the established and verified `ProductPricingPort` pattern across both Inventory and Taxonomy:

### 1. Inventory Decoupling (`ProductInventoryPort`)
- Define a comprehensive `ProductInventoryPort` in `rustok-product::ports::inventory`.
- The port specifies operations required during the product catalog lifecycle:
  - `load_available_quantities`: query available stock quantities for variant projections.
  - `load_available_inventory_by_variant_for_public_channel`: channel-scoped inventory derivation.
  - `bootstrap_variants_in_tx`: author initial variant stock records within product write transactions.
  - `update_initial_quantity_in_tx`: update variant quantity in transaction.
  - `delete_records_for_variants_in_tx`: clean up stock records during variant/product deletion.
- Introduce `InventoryConnection<'a>` supporting both `&DatabaseConnection` and `&DatabaseTransaction`.
- `CatalogService` accepts an optional `Arc<dyn ProductInventoryPort>` via `with_inventory_port(...)`.
- When no inventory port is attached (e.g. standalone microservice deployment or isolated Product tests):
  - Catalog projections report zero/unmanaged stock gracefully without failing SQL queries.
  - Bootstrap with empty quantities is a safe no-op.
  - Product and variant deletion with affected SKUs fails with `StateUnverified`. A missing provider cannot verify that Inventory has no stock or retained history for those SKUs.
- Relocate the concrete adapter (`InventoryProductInventoryPortAdapter`) to `crates/modules/rustok-inventory`.
- `rustok-inventory` depends on `rustok-product` (strictly acyclic: `inventory -> product`).
- Remove `rustok-inventory` from `crates/modules/rustok-product/Cargo.toml`.

### 2. Taxonomy Decoupling (`ProductTaxonomyPort`)
- Define `ProductTaxonomyPort` in `rustok-product::ports::taxonomy`.
- The port specifies tag name resolution and category synchronization contracts:
  - `resolve_tag_names`: resolve term names for product tags by tenant and locale.
  - `sync_category_in_tx`: synchronize created/updated catalog categories into the taxonomy tree.
- `CatalogService` accepts an optional `Arc<dyn ProductTaxonomyPort>` via `with_taxonomy_port(...)`.
- When no taxonomy port is attached:
  - Tag reads with stored relations report a dependency failure. Reads without tag relations do not call Taxonomy.
  - Category creation that requires Taxonomy synchronization fails if the provider is absent.
- Relocate the concrete adapter (`TaxonomyProductTaxonomyPortAdapter`) to `crates/modules/rustok-taxonomy`.
- `rustok-taxonomy` depends on `rustok-product` (strictly acyclic: `taxonomy -> product`).
- Remove `rustok-taxonomy` from `crates/modules/rustok-product/Cargo.toml`.

### 3. Composition Root Wiring
- In `apps/server`, composition root (`commerce_provider_runtime.rs`) wires:
  - `CatalogService::new(db, event_bus).with_pricing_port(...).with_inventory_port(...).with_taxonomy_port(...)`.
- In `rustok-product-catalog-service`, the daemon starts with pure local catalog storage and optional remote port adapters if configured.

## Sources of truth and ownership

- `rustok-inventory` is the single source of truth for stock: the `inventory_*` tables, stock levels, and the rules that refuse a quantity write or a deletion.
- `rustok-taxonomy` is the single source of truth for the `taxonomy_*` tables, term names, and the taxonomy tree.
- `rustok-product` owns `products`, `product_variants`, the catalog lifecycle, and the two port contracts (`rustok-product::ports::inventory`, `rustok-product::ports::taxonomy`).
- Each provider module owns its adapter (`InventoryProductInventoryPortAdapter`, `TaxonomyProductTaxonomyPortAdapter`).
- The composition root (`apps/server`, `rustok-product-catalog-service`) owns which adapters are attached.

## Invariants

- `rustok-product` has zero direct SQL queries against `inventory_*` and `taxonomy_*` tables.
- `rustok-product/Cargo.toml` contains no dependencies on `rustok-inventory` or `rustok-taxonomy`.
- The Cargo dependency graph is strictly acyclic: `pricing -> product`, `inventory -> product`, `taxonomy -> product`.
- When run against a database containing only `products`, `product_variants`, and `sys_events`, `rustok-product` operations complete without missing-table errors.
- Monolith composition in `apps/server` preserves transactional atomicity through port connections.

## Non-goals

- Merging inventory or taxonomy models into product entities.
- Removing inventory or taxonomy capabilities from the platform monolith.

## Data, transaction, and concurrency boundary

- The `*_in_tx` operations of both ports run on the `&DatabaseTransaction` of the Product write. In the monolith the Product mutation and the Inventory or Taxonomy mutation therefore commit or roll back together.
- Read operations accept `InventoryConnection<'a>` or `TaxonomyConnection<'a>` as appropriate. These embedded seams let a projection assembled during a write reuse that transaction and see its updates.
- The provider decides whether the transaction it is given is sufficient. The port reports a refusal as a finite blocker (`ProductInventoryDeletionBlocker`, `ProductInventoryQuantityBlocker`), including unsupported isolation and a concurrent change.
- One catalog deletion is bounded to `MAX_CATALOG_DELETE_VARIANTS` (256) variants; the deletion blocker `LimitExceeded` reports a larger request.

## Context dimensions

- Tenant: every write operation of the inventory port and the channel-scoped stock read carry `tenant_id`; `resolve_tag_names` resolves by tenant.
- Channel: `load_available_inventory_by_variant_for_public_channel` takes the public channel slug.
- Locale: `resolve_tag_names` resolves term names by locale. Stock quantities have no locale.
- Actor: the inventory write operations carry `actor_id`.

## Events and projections

- The decision text adds no event. Stock notifications stay with Inventory: the quantity blockers `EventUnrepresentable` and `PublicationUnverified` are part of the port contract.
- The storefront and catalog projections of Product read stock through `load_available_quantities` and `load_available_inventory_by_variant_for_public_channel`. Without an attached inventory port they report zero or unmanaged stock.
- Tag names in Product projections come from `resolve_term_names`. Stored relations require a configured Taxonomy provider to resolve their names.

## Failure semantics

- No inventory port attached: stock reads return zero or unmanaged stock, a bootstrap with empty quantities is a no-op, and deletion of affected SKUs fails with `StateUnverified`.
- No taxonomy port attached: resolving stored tag relations reports an unavailable dependency. Operations that require Taxonomy writes fail without committing the Product write.
- A port attached and the provider refuses: the refusal reaches the caller as `CommerceError::InventoryDeletionBlocked` or `CommerceError::InventoryQuantityBlocked` with the blocker. Inside a Product write the error fails the operation and the transaction is not committed.
- Not decided here: the outcome of a Product write that supplies non-zero initial quantities when no inventory port is attached. The pricing decision this one mirrors fails closed in the matching case (`PricingProviderRequired`).

## Migration and cutover

1. Define `ProductInventoryPort` and `ProductTaxonomyPort` in `rustok-product::ports`.
2. Move every Inventory and Taxonomy call in `rustok-product` behind the ports (`projection.rs`, `helpers.rs`, `storefront_http_read_port.rs`, `inventory.rs`, `commands.rs`, `error.rs`, `tags.rs`, `categories.rs`).
3. Implement the adapters in `rustok-inventory` and `rustok-taxonomy`.
4. Wire the adapters in the `apps/server` composition root.
5. Remove `rustok-inventory` and `rustok-taxonomy` from `crates/modules/rustok-product/Cargo.toml`.

The decision names no schema change and no data migration.

Implementation state at `8bcd9b749d` (2026-11-11), read from the tree: steps 1, 2, 3 and 5 are present. Both port contracts and both adapters exist, `rustok-product` has no reference to `rustok_inventory` or `rustok_taxonomy` in `src`, and `crates/modules/rustok-product/Cargo.toml` lists `rustok-taxonomy` under `[dev-dependencies]` only. Step 4 is not present: `in_process_product_inventory_port`, `in_process_product_taxonomy_port`, `with_inventory_port` and `with_taxonomy_port` have no caller outside the crates that define them, while the pricing port of the mirrored decision is attached in `apps/server/src/services/commerce_provider_runtime.rs`. Until a composition root attaches the two ports, every Product service runs on `NoopProductInventoryPort` and `NoopProductTaxonomyPort`, with the effects listed under Failure semantics. The invariant "Monolith composition in `apps/server` preserves transactional atomicity through port connections" does not hold yet, which is why the implementation status is `In progress`.

## Alternatives considered

- Keeping the direct Cargo dependencies and calls from `rustok-product` into Inventory and Taxonomy: rejected for the reasons in Context (the standalone catalog service cannot run on a Product-only schema, and Product reads tables it does not own).

No other alternative is recorded for this decision.

## Verification

- `cargo check -p rustok-product` passes without `rustok-inventory` and `rustok-taxonomy` in dependencies.
- `cargo test -p rustok-product --lib` passes with mock/unattached ports.
- `cargo check -p rustok-inventory` and `cargo check -p rustok-taxonomy` pass with port implementations.
- `cargo check -p rustok-product-catalog-service` passes.

## Consequences

- `rustok-inventory` and `rustok-taxonomy` gain a Cargo dependency on `rustok-product`; `rustok-product` loses both.
- `rustok-product-catalog-service` can run against a schema that holds only the Product tables.
- The host wires Inventory and Taxonomy for profiles that need them. Without those providers the bounded profile can still show unmanaged stock. Deletion that affects SKU inventory, resolution of stored tag relations, and category synchronization require their respective providers.


## 2026-12-23 continuation: portable native Inventory collaboration

The original in-process semantics and owner placement are unchanged. The
contract declaration, inputs, finite blockers and typed collaboration failure
now live in `rustok-product-ports::inventory_lifecycle`, with no dependency on
SeaORM, Product runtime or Inventory runtime. The concrete transaction,
connection and storage-error associated types are bound only by the native
owners; Product maps the collaboration error into its existing CommerceError
and Inventory continues to own bootstrap, quantity, SKU sync and deletion
persistence. A caller-owned transaction must never be replaced with a newly
opened connection or separately committed. This is a native contract, not an
RPC transaction or an assertion of remote atomicity.

The corresponding Product-owned `ProductVariantInventoryTransactionPort`
separately exposes the same nonlocking identity and locking parent proof in a
borrowed native transaction. The host supplies it from the selected Product
runtime alongside the portable availability observation. Inventory's selected
reservation and quantity operations require it before starting a transaction;
no independent Product runtime may be manufactured when that capability is
absent. The lock sequence and finite deletion/quantity blockers remain intact.
Native compatibility constructors explicitly compose the local Product adapter.
Batch identity, Product deletion proof, source history and remaining legacy
consumers still need migration, so this is not full Inventory strict FBA.


## Native deletion, history and reverse stock reads (2026-12-23)

The existing native Product reference contract also carries a minimal
nonlocking parent proof, bounded cursor page, exact sorted owned SKU subset
and complete sorted SKU deletion lock. The Product adapter uses its original
queries; Inventory never substitutes a local query for the selected native
capability. Deletion's outer plan and its retained source proof use that
same capability and transaction, with parent proof remaining nonlocking.
Selected reservation and quantity writers likewise retain the capability when
recording source revisions. A standalone baseline/warehouse visibility writer
can explicitly select the native Product reference through
`InventorySourceHistory::with_product_reference`. Baseline cursor replies are
bounded, strictly ordered and checked before the next page is committed.

The server constructs the reverse stock lifecycle adapter and the selected
embedded Product catalog with the same native capability. Stock projection
reads use the caller's borrowed transaction when supplied; a pool handle
instead receives a short read scope rolled back after the bounded Product
proof and Inventory-only projection, with no mutation or independent commit.
The previous generic public-channel reads and legacy local construction
remain separately identifiable compatibility paths. Native shipment, return,
cancellation and source-channel compatibility bindings now call the
transaction contract, but do not yet select a host-provided binding in all
entrypoints. Product's runtime dependency therefore remains visible until
those factories and ordinary read helpers are migrated. No wire transaction
or remote reservation is implied.


## Explicit host composition and runtime cutover (2026-12-23)

Inventory no longer declares Product in its production dependency graph.
Native Product references are constructed by the Product owner factory and
supplied explicitly by the caller/host as a pair (availability read and
borrowed transaction capability) or as the native-only capability. Native
compatibility constructors are explicit composition in Commerce, Distribution
and server/test roots, not a local fallback in Inventory. Inventory's
production API requires the capability for ordinary projections and all native
stock operations, including physical shipment/return/cancellation and channel
history. Test-only Product dependencies exercise the real owner. The deleted
generic local database fallback is not a supported public contract.

The native ORM handle remains a composition-time type binding, not a
dependency of Product or Inventory portable ports. Remote read-only profiles
may supply the portable reference; they cannot invent a co-located transaction
capability. This decision does not add an external package delivery or cluster
gate.
