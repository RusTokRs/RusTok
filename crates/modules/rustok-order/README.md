# rustok-order

Administrative Flex attached-value update/clear uses explicit Order-owned embedded transaction commands. The host admits Flex and Order against current module policy; Order locks its aggregate, reads the current field schema and persists shared/localized values in that same transaction. Non-Flex operational metadata remains intact. This is not a remote FBA write contract.

## Known Limitations / Pending Implementation

Order still imports the Flex runtime for attached fields. The [contract
migration](docs/implementation-plan.md#flex-attached-values) must preserve
the shared transaction and localized values.

The mandatory bounded saved-inventory-binding read and its return-restock consumer are source-only.
The original six projections remain intact; compilation, SQL, mounted/remote parity and regressions
are unrun. This read is not shipment/cancellation movement provenance or stock availability. See the
[read contract](docs/order-read-port.md#saved-binding-return-restock-continuation-2026-10-31).

## Purpose

`rustok-order` is the default order submodule of the `Ecommerce` family.

## Build features

The default `server` feature enables the Order runtime and includes the owner
migrations. It explicitly enables `rustok-api/runtime` for the embedded
tenant Order status reader's `HostRuntimeContext`; it does not require the
API GraphQL/HTTP server feature. The global installer migrator selects only
`migrations` and reads
the same historical schema through `OrderMigrationSource`, without linking
the Order service or AI connector. This does not admit live Order removal.

## SQLite checkout identity upgrade

Order stores checkout identity UUIDs as the 16-byte values bound by SeaORM. The
forward migration `m20261218_000122_normalize_sqlite_checkout_identity_uuids` converts
historical textual checkout operation, cart and result IDs in place, keeping the
Order/tenant link, hashes and creation time. It requires the parent Order IDs to
already use the owner storage format. Conflicting or malformed rows abort without
changing the data or removing existing guards. Writes still enforce the tenant/Order
link and allow only previously unset facts to be filled.

Quiesce SQLite writers and make a backup before applying it. The SQLite migration
is forward-only; restore that backup if the upgrade must be reverted. PostgreSQL
and MySQL do not change. The targeted Order lifecycle suite exercises both the
predecessor data upgrade and the normal checkout/compensation path.

## Responsibilities

- Own the order write-side schema, service, and status transitions.
- Persist order snapshots and line items independently from catalog ownership.
- Persist item-level return lines in `order_return_items` with order-owned quantity and line-item validation, plus resolution links (`resolution_type`, `refund_id`, `order_change_id`) that let refund/exchange/claim orchestration attach without moving payment logic into order storage.
- Persist `order_changes` draft/edit skeletons with preview/apply/cancel lifecycle metadata before transport orchestration is added.
- Persist typed order adjustments as language-neutral promotion/discount snapshots.
- Own dashboard order analytics snapshots (`OrderStatsSnapshot` and
  `load_order_stats_snapshot`) derived from saved orders.
- Persist discounted order pricing as `base/compare-at` line-item prices plus
  typed `order_adjustments`, instead of collapsing sale savings into a second
  implicit price field.
- Persist first-class `shipping_total` so checkout can snapshot delivery charges
  into orders without recomputing totals from cart context later.
- Persist first-class tax-line `provider_id` so order snapshots stay stable when
  the tax engine moves beyond the default region-based provider.
- Resolve order-owned Flex attached custom fields through the shared `flex`
  multilingual attached-value contract while preserving non-Flex operational
  metadata in `orders.metadata`.
- Publish transactional order lifecycle events through the event transport
  selected by the host.
- Publish a module-owned Leptos admin UI package in `admin/` for order
  operations and lifecycle handling.
- Persist owner-owned `order_command_receipts` for post-order mutation replay, payload-conflict detection, and fail-closed receipt recovery.

## Interactions

- Depends on `rustok-core` for module contracts and permission vocabulary.
- Depends on `flex` for shared attached localized-value storage helpers used by
  order custom-field multilingual flows.
- Uses `rustok-events` schemas and the transactional publisher in `rustok-core`.
- Used by `rustok-commerce` as the default order submodule of the ecommerce family.
- Keeps product and variant references as snapshots so the order domain does not depend on
  the product module as a lower-level shared layer.
- Snapshots adjustment source identity in `source_type/source_id` and keeps localized promotion display
  labels outside order-owned business storage.
- Receives checkout pricing snapshots after payment collection is calculated from
  net cart totals, so order totals do not reapply hidden discounts.
- Receives the same net total contract with `shipping_total`, keeping order
  totals aligned with payment collection and ready for later shipping-promotion
  layering.
- Receives provider-aware tax-line snapshots from checkout instead of relying on
  implicit region-only tax semantics.
- Receives shipping-scoped promotions through the same typed adjustment
  contract, so delivery discounts do not require a second implicit order total
  path.
- Exposes returns as order-owned records with optional item-level lines and resolution references while refund/exchange/claim execution remains outside the order write model.
- Exposes order-change preview/apply/cancel service primitives as an order-owned skeleton; cross-domain transport and payment/fulfillment side effects remain outside this module.
- Exposes order dashboard statistics as an owner-owned read helper consumed by
  `apps/server` only for root dashboard composition.
- `apps/admin` consumes `rustok-order-admin` through manifest-driven composition,
  while GraphQL/REST order transport remains in `rustok-commerce`.

## Fulfillment capability gap

Order snapshots currently carry shipping totals and profile facts for the
shipping-aware checkout path. The target also records whether each line requires
physical fulfillment. Digital lines remain valid order/payment items without shipment
state; physical lines alone may be assigned to fulfillment items. An unavailable
Fulfillment provider must not make digital-only order creation or reads unavailable.
See [`docs/architecture/settings.md`](../../../docs/architecture/settings.md).

## Entry points

- `OrderModule`
- `OrderService`
- `load_order_stats_snapshot`
- `OrderStatsSnapshot`
- `rustok-order-admin`
- `dto::*`
- `entities::*`

See also `docs/README.md` and [CRATE_API.md](CRATE_API.md).
