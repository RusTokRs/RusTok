# Product Bundles Crate API Specification

## Public surface

### Primary Public Modules
- `dto`: Input and output data transfer objects (`CreateBundleInput`, `BundleItemInput`, `BundleDto`).
- `entities`: SeaORM entity definitions for bundles, items, and translations.
- `error`: Strongly typed domain error variants (`BundleError`, `BundleResult`).
- `migrations`: SeaORM migration chain for bundle schemas.
- `module`: Lifecycle descriptor `ProductBundlesModule` implementing `RusToKModule`.
- `ports`: Owner-defined cross-boundary port `BundlePort`.
- `services`: Domain service layer (`BundleService`) for bundle lifecycle and items.

## Platform Capability Bindings
- **RusToKModule Implementation**: `ProductBundlesModule` in `src/module.rs`
- **Module Slug**: `product_bundles`
- **Module Name**: `Product Bundles`
- **Module Kind**: `ModuleKind::Optional`
- **Dependencies**: `["product"]`
- **Permissions**:
  - `Permission::PRODUCTS_READ`
  - `Permission::PRODUCTS_UPDATE`
- **Runtime Extensions**: None.
- **Database Migrations**: Sea-ORM migrations defined in `src/migrations/mod.rs` (bundle tables, item relationships, translation locales, and composite foreign keys).

## Domain Collaborations
- **Product**: Selected storage-neutral ProductStructuralReferencePort proves Product and SKU-parent references in the Bundle transaction. No direct Product runtime; native composite FKs and receipt ordering are preserved. Missing/malformed proof refuses nonempty writes, completed replay does not consult Product.
- **Outbox**: Provides the durable idempotency receipt ledger through `rustok_outbox::idempotency`. Bundle lifecycle events are not currently published.
- **Commerce**: host-selected public Bundle reads and receipt-bound commands; no direct owner runtime import or implicit fallback.

## Minimum Contract Set
- `BundleService`: Sovereign domain service managing bundle creation, item additions, updates, and removals.
- [`ProductBundlesReadPort` and `ProductBundlesWritePort`](ports/src/lib.rs): published inter-module contracts, canonical DTOs, typed PortError and stable caller key with no ORM/runtime. The owner implements reads and receipt-bound commands; `BundlePort` remains a local compatibility trait.
  On PostgreSQL and SQLite, detail reads by ID, slug, or owning Product
  select the bundle, translations and items in one snapshot.
  `list_bundles` uses that same snapshot policy for its total and page.
  List ordering is creation time descending, then ID descending.
  Out-of-range pages return no items and retain the exact total.
- `scoped_caller_idempotency_key`: Stable SHA-256 digest derivation for caller idempotency keys across native and GraphQL transports (`BUNDLE_CALLER_IDEMPOTENCY_NAMESPACE`).

### Input DTOs/Commands
- `CreateBundleInput`: Target product ID, bundle type, status, optional discount rules.
- `UpdateBundleInput`: Bundle status, pricing overrides, item selections.
- `AddBundleItemInput`: Target bundle ID, product variant ID, quantity, sort order.
- `UpdateBundleItemInput`: Quantity, sort order, optional pricing adjustment.

### Domain Invariants
- **Strict Positive Quantities**: Item quantities in bundle compositions must be strictly positive (`quantity > 0`).
- **Composite Tenant Integrity**: All bundle parent and child items must belong strictly to the same tenant.
- **Idempotency Digest Stability**: The caller idempotency namespace formula (`commerce-graphql-bundle:<op>:<digest>`) is durable and must never change without a backward-compatible migration window.
- **Decimal Non-Negativity**: Bundle discount adjustments and price overrides must remain non-negative.

### Events / Outbox Side Effects
- Bundle creation, update, deletion, item addition, and item removal complete durable owner receipts in the same database transaction as the corresponding mutation.
- Bundle lifecycle outbox events are **not implemented**. The receipt ledger is not an event stream; future lifecycle publication requires an accepted shared `rustok-events` contract, registered event variants/schemas, and canonical digests.

### Errors / Failure Codes
- `BundleError::NotFound`: Target bundle or child item not found.
- `BundleError::Validation`: Non-positive quantities, invalid discount formats, or NUL bytes in inputs.
- `BundleError::Conflict`: Duplicate unique constraint or idempotency receipt race.
- `BundleError::Database`: Underlying database storage failure.
- `BundleError::Outbox`: Durable receipt-ledger failure; command ingress maps it to a retryable unavailable response.
