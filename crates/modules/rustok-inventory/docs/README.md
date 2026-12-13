# Documentation `rustok-inventory`

`rustok-inventory` is the default inventory submodule of the `ecommerce` family.

Stock, reservation and source-history publishers receive the host-selected
`rustok_core::events::TransactionalEventBus`. Source history uses the committed
change or baseline UUID for the write-once event. See the [Events contract](../../../../docs/architecture/event-flow-contract.md).

For the explicitly enrolled same-schema PostgreSQL stock backfill, Inventory
stores a scope-bound checkpoint. It advances only in the transaction that
commits the corresponding Index page, and it is not a delivery watermark
or a new stock source. See the
[Inventory–Index bridge](../../rustok-distribution/docs/inventory-index.md).

Current prerequisite: [history-preserving Product/Variant deletion](./implementation-plan.md#catalog-deletion-safety-2026-11-01-source-only)
with 31 Rust/10 Node definitions uncompiled/unrun, not SKU retirement or an Inventory Index
source/tombstone. The [source packet](../contracts/evidence/catalog-deletion-source.json) records
read-only evidence separately from compiler, SQL, migration and runtime gates.

Previous source continuation: [reservation facts and acknowledged typed delivery](./implementation-plan.md#reservation-fact-delivery-continuation-2026-11-01-source-only),
following [Inventory-owned adoption](./implementation-plan.md#reservation-adoption-into-order-2026-10-31-source-work)
and the anonymous release prerequisite. Current context, canonical transactional facts and explicit
Search refetch are wired in source; regression sources remain uncompiled/unrun. Rust digests,
actual SQL/relay/Iggy/restart/Search, generic Index and Product step 8 are not certified.

Product initial stock bootstrap admits the complete bounded SKU batch
(distinct nonnil identities, actor and nonnegative quantities) before creating
a location. It proves the tenant-owned SKU and parent under the existing
Variant lock, then re-reads and locks the actual active tenant-owned location
before creating item/level/history rows. A stale, foreign or archived location
model is not proof of permission to allocate stock. The direct bootstrap
entry point independently verifies the same ownership. Product retains its
caller-owned transaction; no new warehouse fallback is introduced. Focused
integration regressions are authored, not executed.

Anonymous reserve verifies that the selected level's saved reserved counter
covers all active claims, including keyed consumer allocations, under the
shared item lock. The shared claim aggregate explicitly refuses sums above
i32::MAX before casting; missing groups represent zero only after that check.
The selected level uses a current locking read with a bounded identity check;
the counter update matches the original item, location and counters. This
prevents additional allocation against underreported claims, without releasing
or repairing existing reservations. Regression sources are authored, unrun;
real database concurrency and ambiguous commit recovery remain unverified.

Native quantity reservation/check responses and Product quantity projections
share the checked availability reducer. All three physical counters
(stocked, reserved, incoming) must be nonnegative; signed net availability
is retained for legitimate backorders. The reducer refuses nil identities,
duplicate SKU item bindings, duplicate level IDs and item/location bindings,
and more than 4096 selected levels per item. Anonymous release also refuses
negative physical stock before applying its plan. Existing empty-item
projections still yield zero; a missing item is not synthesized. The
visibility and identity selection of each caller is unchanged, and the
projection's per-item reduction bound is not a database query row limit.
Regression sources are authored or corrected, not executed.

Native availability checks, zero-quantity reserve/release, positive anonymous
release and reserve item selection now use a bounded two-row identity probe.
Multiple or invalid items are refusals rather than arbitrary first matches;
missing-item semantics remain unchanged. Global and channel Product projections
share chunked item/level loaders: at most 256 requested SKU identities per
item query and at most 16 items per level query with an explicit overflow
sentinel and per-item 4096 original-level bound. Public location reads are
chunked as well. Excess original levels refuse before visibility filtering.
No incomplete result is returned as a valid stock total. The bounds limit
each query, not the total memory of an arbitrary caller batch. Tests are
authored, not executed.

Physical quantity set/adjust now retains the complete locked level snapshot
and verifies the saved ordered level identities and counters against the
planned successor before source history and event publication. Exact-one
affected rows alone are not proof that the planned quantity persisted.
Unexpected counter changes (including other original levels) refuse the
caller transaction. The no-op path is unchanged; Product's quantity hook
shares the verification. Regression source is authored, not executed.
This does not introduce a durable receipt or a new cross-owner revision.

The exported channel availability check and native service now resolve the
current tenant-owned SKU and parent before applying backorder policy. The
compatibility projection-input policy is not authorization: stale or forged
continue cannot bypass the current Product policy or a missing SKU. Negative
request quantities refuse before storage reads. The positive backorder result
remains advisory availability, not a warehouse allocation or a reservation
receipt; actual allocation retains its own locked channel eligibility checks.
Regression source authored, not executed.

## Translation journal ordering

The Stock Location translation journal uses tenant-local commit positions on
PostgreSQL for coverage and inventory pagination. SQLite already serializes
writers and keeps its existing ordered row sequence. An old `v1` checkpoint
replays the retained journal instead of keeping a potentially skipped commit.
Apply `m20261208_000028_order_stock_location_translation_change_commits` before deploying the new reader
and drain old inventory workers before persisting versioned checkpoints.

## Purpose

- inventory service logic;
- stock-related migrations;
- `InventoryModule`, `InventoryService`, and native admin stock write endpoints;
- module-owned admin UI package `rustok-inventory/admin` for inventory visibility,
  low-stock triage and variant-level stock inspection.

## Scope

- runtime dependency: `product`;
- the module owns the inventory/stock boundary and the operator read-side UI surface
  for stock levels;
- the backend read-side for the admin routes through canonical Product catalog service DTOs
  for product/variant/price/translations and inventory-owned stock queries for native server-function read transport;
- admin UI read-side now goes only through inventory-owned `admin/src/core.rs`, `admin/src/transport/mod.rs`, explicit native `#[server]` functions in `admin/src/transport/native_server_adapter.rs`, and explicit Leptos adapter `admin/src/ui/leptos.rs`; commerce GraphQL fallback, `admin/src/transport.rs`, pre-FFA `admin/src/api.rs`, `rustok-graphql`, and token/tenant-slug fallback parameters are absent;
- dedicated native inventory write/validation endpoints `inventory/variant/set-quantity`,
  `inventory/variant/adjust-quantity`, `inventory/variant/reserve-quantity`,
  `inventory/variant/release-reservation` and `inventory/variant/check-availability` have already been extracted
  to a module-owned surface without GraphQL selected path and return typed write/validation results;
  set-quantity treats the requested quantity as the target available quantity and preserves
  the existing reserved stock, while backorder policy `continue` is normalized case-insensitively
  in the service/read-side and commerce checkout/storefront compatibility semantics through an exported
  inventory-owned policy helper; further non-admin/channel-aware parity is handled separately from the admin UI scope;
- public-channel inventory visibility/projection helpers (`normalize_public_channel_slug`, metadata allowlist parsing, channel-visible available quantity loaders, `PublicChannelInventoryProjection` / `PublicChannelInventoryVariantProjectionInput` and `load_inventory_projection_by_variant_for_public_channel`) belong to the inventory crate and are reused by the umbrella `rustok-commerce` for storefront/checkout compatibility without duplicating backorder policy branching in the commerce DTO adapter;
  the admission helper rejects malformed metadata/visibility containers and any
  invalid or repeated explicit allowlist element before matching a channel.
  Missing lists in valid settings objects and explicit empty arrays retain
  unrestricted semantics; no stored data is rewritten. The best-effort
  extraction helper is not an authorization or visibility decision.
- `BootstrapService` is the inventory-owned native transaction-sharing contract for
  product variant bootstrap; it creates default locations and initial inventory rows and
  loads available quantities without transferring inventory persistence ownership to product;
- common DTOs, entities and error surface come from `rustok-commerce-foundation`.

## Integration

- the module is part of the ecommerce family and must maintain its own storage/runtime boundary
  without returning responsibility to the umbrella `rustok-commerce`;
- the admin read transport delegates product catalog queries to the Product owner service and
  resolves stock levels from inventory;
- inventory-owned admin UX and read facade are published through `rustok-inventory/admin`;
  read-side and targeted set/adjust/reserve/release quantity plus check-availability flows go through native inventory-owned server-function surface without commerce GraphQL selected path;
- cross-module contract changes must be synchronized with `rustok-commerce`
  and neighboring split modules.

## Verification

- `cargo xtask module validate inventory`
- `cargo xtask module test inventory`
- targeted commerce tests for the inventory domain when changing runtime wiring

## Related documents

- [README crate](../README.md)
- [README admin package](../admin/README.md)
- [Commerce split plan](../../rustok-commerce/docs/implementation-plan.md)
- [`rustok-inventory` implementation plan](./implementation-plan.md)
- [Inventory Port Diagnostic Safety](./inventory-port-diagnostic-safety.md)
- [Admin Client Transport Error Safety](./admin-client-transport-error-safety.md)
- [Admin Native Error Safety](./admin-native-error-safety.md)
- [Availability Quantity Local Context](./availability-quantity-local-context.md)
- [Availability Quantity Owner Context](./availability-quantity-owner-context.md)
- [Reservation Local Context](./reservation-local-context.md)
- [Reservation Owner Context](./reservation-owner-context.md)

## Shipment source continuation

The [native shipment handoff](../../rustok-commerce/docs/implementation-plan.md#shipment-stock-provenance-source-evidence)
and [owner API](../CRATE_API.md#native-shipment-provenance-2026-11-01-source-only) record the
new bounded provenance/return-overlap implementation and additive migration. Source guards
are not SQL/locking, compiled regression or deployment evidence; Product step 8 stays open.
Native elapsed-budget gates now include awaited locks/reads, batch writes and return; failed
preparation still rolls back rather than retaining probes or refreshing the admitted budget.

## Native stock outbox continuation

The [native API](../CRATE_API.md#native-stock-outbox-2026-11-01-source-only) and
[plan/evidence](implementation-plan.md#native-stock-outbox-continuation-2026-11-01-source-only)
now include I-owned canonical invalidations in the physical write transaction. No new event
schema/public capability exists; preparation/exact replay/no movement do not publish. Global
availability snapshots are descriptive, never movement deltas. All 16 additional Rust/10 Node
cases remain unrun; Search source wiring is not delivery, generic Index or step-8 certification.

## Anonymous quantity prerequisite

The [current owner contract](../CRATE_API.md#anonymous-quantity-reservations-2026-11-01-source-only)
and [plan/evidence](./implementation-plan.md#anonymous-quantity-reservation-release-2026-11-01-source-only)
replace the independent quantity FIFO reducers with exact anonymous allocation/location effects.
Scoped selectors refuse instead of being ignored; keyed claims remain protected. The 27 Rust/10
Node regression definitions are unrun. Quantity operations remain non-idempotent; ordinary
reservation typed invalidations, delivery/consumers and Product step 8 remain unfinished.

## Canonical source delivery continuation (2026-11-02; uncompiled)

[Owner API](../CRATE_API.md#inventory-source-canonical-delivery-2026-11-02-source-continuation)
separates Changed from final BaselineActivated: retained UUID/version/current actor share the
actual caller transaction; staged pages do not announce ready SKUs. Product actors are forwarded
explicitly. Required module handling cannot silently succeed as broker-only delivery.
[Evidence](../contracts/evidence/source-delivery-source.json) lists 26 new Rust/10 Node definitions,
all unrun. Selected authoritative source/initial replay/Index and full operator-client recovery
remain pending. Reads never fabricate missing historical facts; no live baseline before real
handlers and operator recovery.
