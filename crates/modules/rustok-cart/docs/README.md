# `rustok-cart` Documentation

`rustok-cart` is the default cart submodule of the `ecommerce` family.

Cart uses the selected portable Channel locale transaction contract for
channel-scoped language admission and active display. Fresh creation
materializes the exact admitted locale (the Channel default only when omitted)
in the Cart pricing scope before pricing. Existing-cart writes admit the
physical namespace first, observe and pin the Channel policy, then verify the
same Channel identity under the Cart lock. Context/checkout price adoption
requires the exact normalized locale; an absent or disabled language cannot
be replaced after a quote. Independent authoring uses explicit canonical
language or the neutral presentation seed, without a publication grant.
Retained checkout and lifecycle projections use saved locale/title data;
they do not reacquire publication authority. Response construction and
rollback remain on the original transaction.

## Purpose

- schema `carts`, `cart_line_items` and `cart_line_item_translations` (localized line-item titles extracted from base rows);
- `CartModule` and `CartService`;
- persisted cart context snapshot: `region_id`, `country_code`, `locale_code`, `selected_shipping_option_id`,
  `customer_id`, `email`, `currency_code`;
- typed `cart_adjustments` for promotion/discount snapshot: `source_type/source_id`, `amount/currency_code`,
  optional line-item binding and language-neutral metadata without display label;
- cart lifecycle: `active -> checking_out -> completed` and `active -> abandoned`;
- CRUD line items, total calculation, seller-aware delivery-group snapshot with canonical `seller_id` and locale/country snapshot normalization for storefront context;
- repricing line items on quantity change or storefront context change (region/channel), where pricing discount
  normalizes into `base/compare_at unit_price` plus pricing-owned `cart_adjustments`, so that persisted `unit_price`
  does not drift between effective sale price and base row;
- module-owned storefront package `rustok-cart/storefront` for cart inspection and safe line-item decrement/remove actions.

## Scope

- the module does not depend on the `rustok-commerce` umbrella to avoid creating a cycle;
- product/variant references in the cart are stored as snapshot references, not as mandatory cross-module foreign keys;
- cart stores a snapshot of storefront context, but does not own region/locale policy: Channel owns language enablement under the [accepted decision](../../../../DECISIONS/2027-01-01-channel-owned-language-policy.md); the selected Channel transaction participant uses the same Cart transaction and a separate active namespace fence. Commerce orchestrates cross-owner operations; general storefront language selection is still undergoing cutover;
- GraphQL and REST transport still remain behind the `rustok-commerce` facade;
- storefront cart UI now lives inside the module itself and does not return cart ownership back to the host or umbrella UI.

## Integration

Native module selection requires `tax`, `region`, and `fulfillment`; the package and runtime metadata declare identical edges. Tax calculations use the existing owner port, Region reads use the caller transaction, and Fulfillment is also a migration prerequisite. Missing or disabled mandatory providers must not be bypassed by selecting Cart. The existing active-composition rollout must admit the added Tax membership before upgrading an older commerce deployment; full runtime and upgrade verification remains pending.

- the module is part of the ecommerce family and must maintain its own storage/runtime boundary without returning responsibility to the umbrella `rustok-commerce`;
- transport and GraphQL are still published via `rustok-commerce`, but the storefront cart read-side, seller-aware delivery-group snapshot and safe line-item write-side have already been extracted into a separate module-owned surface `rustok-cart/storefront`;
- cart delivery grouping and shipping selection use only canonical `seller_id` plus shipping profile; `seller_scope` is not read as a grouping or selection fallback.
- `cart_adjustments` are the source of truth for the discount snapshot in the cart: `subtotal_amount`, `adjustment_total`
  and net `total_amount` do not depend on default locale or localized promotion label.
- selected shipping options now materialize as first-class `shipping_total`: persisted cart total
  is calculated as `subtotal - adjustments + shipping_total (+ tax for tax-exclusive region)` instead of
  an implicit legacy shortcut via `selected_shipping_option_id`.
- typed promotion runtime now covers not only cart/line-item scope, but also shipping scope:
  shipping discounts live as `cart_adjustments` with `scope=shipping`, not as a hidden mutation of
  `shipping_total` or a separate non-snapshotting side effect.
- tax calculation is no longer hardcoded directly in `CartService`: the cart runtime now calls
  `rustok-tax-ports::TaxCalculationPort` with a typed tenant/actor/locale/channel/deadline context, and `cart_tax_lines` carry typed `provider_id`, so that future
  external tax engines do not break the cart/order transport contract in a second migration slice.
- storefront transport parity for this layer is already confirmed: `/store/carts/{id}` and storefront
  GraphQL checkout preserve `shipping_total`, `adjustment_total` and shipping-scoped promotion
  metadata without hidden fallback or collapsing the discount into the base price.
- pricing-driven repricing only rewrites pricing-owned adjustments for affected line items and does not mix
  discount snapshot with manual/non-pricing adjustments.
- storefront add-to-cart with a discount also writes the pricing snapshot atomically: line item and pricing-owned
  adjustment are created in a single cart transaction without an intermediate persisted sale-only state.
- typed promotion runtime on top of this layer already supports preview/apply for percentage/fixed discounts
  at cart-level and line-item scope, where the application path does not require raw full-replace of all adjustments.
- aggregate admin GraphQL transport already lifts this runtime as an operator-side preview/apply path
  for `cart`, `line_item` and `shipping` scope, so cart promotions no longer live only at the
  service/test level.
- cross-module contract changes must be synchronized with `rustok-commerce` and adjacent split modules;
- storefront package uses native Leptos `#[server]` functions as the default data layer and keeps GraphQL storefront contract as a fallback.
- the cart owner publishes `guest_access_http::resolve`; HTTP hosts compose this
  adapter instead of owning or duplicating guest-cart token parsing and emission. It currently
  emits a plaintext capability in the response header as well as an `HttpOnly; SameSite=Lax`
  cookie without `Secure`. Browser/header exposure, HTTPS deployment policy and real guest-cart
  restoration must be reviewed and verified before the shared buyer is considered ready.

Tax recalculation reads the public `RegionTaxPolicyProjection` from the host-selected
`CartRegionTaxPolicyRuntime` in the active Cart write transaction.
Region owns country rules, channel-provider map interpretation, and private
table mappings. Cart adapts the typed policy into `TaxCalculationInput` and
retains transaction rollback on missing/foreign regions or storage failure.
The [native Region boundary](../../../../DECISIONS/2026-11-04-region-storage-and-cart-tax-policy.md)
defines the shared-database profile.

Cart depends on `rustok-region-ports`, not the Region owner runtime. A cart
without `region_id` skips the policy read and works without the Region schema.
Scoped carts require a selected transaction-aware provider and matching tenant,
region and channel projection. Absence, invalid replies and timeouts fail closed
and roll back the Cart write.

The host also selects the `TaxCalculationPort` once for storefront, marketplace,
promotion, checkout and journaled recovery. Cart validates the shared Tax result
contract, canonical currency precision and payable bounds before retaining the
new snapshot, with a two-second call budget. Without Region scope no Tax call
is made. Without a selected Tax provider, a regional recalculation fails closed.

## Fulfillment capability gap

Capability evidence must cover digital-only carts with no delivery group, physical
carts with required Fulfillment, and mixed carts whose digital lines never receive a
synthetic shipping selection. The target contract is defined in
[`docs/architecture/settings.md`](../../../../docs/architecture/settings.md).

## Verification

- `cargo xtask module validate cart`
- `cargo xtask module test cart`
- targeted commerce tests for the cart domain when changing runtime wiring

## Related documents

- [README crate](../README.md)
- [Development Plan for `rustok-cart`](./implementation-plan.md)
- [Commerce Split Plan](../../rustok-commerce/docs/implementation-plan.md)
- [Checkout Admission Context](./checkout-admission-context.md)
- [Storefront GraphQL Error Safety](./storefront-graphql-error-safety.md)
- [Storefront Native Error Safety](./storefront-native-error-safety.md)
- [Storefront Native Client Error Safety](./storefront-native-client-error-safety.md)

## Priced quantity adoption (2026-10-30; source only)

The [owner contract](../CRATE_API.md#priced-mutation-adoption-2026-10-30-source-continuation)
and [plan](implementation-plan.md#priced-quantity-adoption-2026-10-30) distinguish Cart's optimistic
material-input fence from a monotonic revision/receipt and from cross-owner price/stock holds.
The public storefront provider preserves original observations for add, quoted quantity changes,
batch repricing and target removal. The old unquoted storefront quantity operation and duplicate
raw storefront provider are retired after migrating their actual callers. New checks/regressions
are source-only/unrun; historical transport evidence above is not evidence for this continuation.


## Atomic context and Pricing adoption (2026-10-31)

The [owner API](../CRATE_API.md#atomic-context-and-pricing-adoption-2026-10-31-source-continuation)
and [source handoff](implementation-plan.md#atomic-context-pricing-adoption-2026-10-31) define the
single neutral context command and explicit Preserve/Reprice semantics. Selected price batches
precede Cart locking; complete price/context/adjustment/marketplace/shipping/tax/totals adoption is
Cart-local transactional. Existing tax/shipping reads remain inside that transaction. Read-only
inspection and frozen checkout recovery do not refresh context or prices. Runtime, database
contention, remote providers and all new regression sources remain unverified/unrun.
