# Documentation `rustok-commerce`

Checkout planning in Commerce consumes the host-selected public Fulfillment shipping reader directly; Cart retains native Region/Tax/shipping composition behind selected admission. Explicit provider withdrawal has no native fallback. Admin promotion in GraphQL and SSR likewise uses the selected public Cart promotion port, with exact request/response scope and bounded calls. Commerce normal/build now excludes the native Cart root; Cart owner composition is host-selected and GraphQL consumes defining portable response types.

This folder contains the documentation for the umbrella module `crates/modules/rustok-commerce`.

## Purpose

- maintain `rustok-commerce` as the umbrella/root module for the ecommerce family;
- hold orchestration, transport and cross-domain contracts that have not yet been extracted into split modules;
- prevent domain ownership from being returned from split modules back to the host layer.

## Scope

- orchestration between `cart/customer/product/region/pricing/inventory/order/payment/fulfillment`;
- REST/GraphQL transport and aggregate orchestration UI surfaces that remain commerce-owned after domain surfaces move to ownership boundaries;
- shared/admin product, storefront product/catalog/order/cart/checkout, admin order/change/return, admin fulfillment, admin shipping and admin payment HTTP handlers on a narrow `CommerceHttpRuntime`; remaining admin/storefront REST adapters are cut by separate owner-boundary slices;
- channel-aware commerce contract over `rustok-channel`, checkout orchestration and cross-domain deliverability semantics;
- maintaining the thin-host role of `apps/server` without returning commerce business logic to the host.

## Integration

- `apps/server` remains the adapter/wiring layer for route, OpenAPI and schema composition;
- split ecommerce modules own their persistence/runtime boundaries, while `rustok-commerce` coordinates cross-domain flow;
- module-owned UI packages are connected by host applications through manifest-driven composition;
- any cross-domain contract changes must be synchronized with the local docs of split modules and the platform central docs.
- embedded FBA provider dependencies and invocation evidence record an explicit
  `contract_id`; Product catalog reads use `product.catalog_read`. This
  identifies the owner port, not the Commerce registry schema or a wire version.


The storefront `GET /store/products` and GraphQL `storefrontProducts` lists
use the Product provider selected by the host. Both delegate to Product when
gRPC is selected. A page requiring tag names returns Product's retryable
unavailable error if the standalone owner lacks Taxonomy.

## Selected atomic Cart checkout admission

REST/GraphQL and the staged workflow select the defining Cart admission,
opaque handle and pricing callback. Exact scope and immutable snapshot
proof are checked before checkpoint and completed replay. Withheld admission
does not synthesize a native owner; an unverified prepared result parks for
reconciliation.

## Cart public transaction participant

The server selects Cart's borrowed-transaction capability for reservation
line proof and Cart settlement. Both are validated in the current Commerce
lease-fenced transaction; no owner-root factory at the consumer. Missing
selection refuses fresh effects; exact retained replay remains available.

## Cart owner identity and marketplace snapshot read

Fresh checkout journal admission requires an explicitly bound Cart identity
reader; retained exact replay remains available without it. The admitted Cart
owner supplies the portable marketplace reader alongside its atomic checkout
handle. The plan builder requires that reader, validates exact tenant/Cart and
unique bounded line membership, and does not instantiate a local Cart reader.
Native host-runtime and transactional participant extraction remain open.

## Historical Order field-definition schema dependency

The Commerce-owned `m20260716_000003_add_order_field_cache_generation_trigger`
uses the canonical DDL in `flex::cache_generation`.
Both migration directions retain the existing trigger identity and explicit
ordering dependency on the shared field-definition generation table. The
Product catalog port fixture uses the existing `flex-ports` contracts. Order
uses Flex for attached custom fields, and the shared schema prerequisite remains. The migration replay/rollback regression is source-only
until compilation and execution are verified.

## Native Collection membership integrity

The Commerce-owned manual membership table uses a mandatory tenant identity and
composite foreign keys to both the Collection and Product parent, preserving the
native hard-delete cascade. The append-only migration
[`m20261224_000001_enforce_collection_membership_tenant`](../src/migrations/m20261224_000001_enforce_collection_membership_tenant.rs)
preserves valid positions and timestamps, rejects corrupt legacy associations
without discarding rows, and follows Product's existing tenant identity migration.
PostgreSQL and SQLite are supported by this native fence; no cross-database cascade
or remote atomicity is implied.

The bounded membership query is a non-serving native comparison over already
admitted Product candidates in one borrowed PostgreSQL snapshot. The existing
Distribution comparison is its only in-tree consumer; it recomputes membership
before sorting, pagination and exact count. There is no mounted membership writer
or materialized membership serving projection. Do not publish a speculative port
or emit a new lifecycle event for an absent consumer.

## Capability classification gap

Current composition makes Fulfillment a static Commerce dependency. The accepted
target distinguishes digital-only checkout from physical fulfillment: digital lines
carry no shipping requirement, physical lines carry a typed requirement into
cart/order snapshots, and mixed carts create delivery groups only for physical lines.
Fulfillment availability therefore gates affected operations rather than the whole
Commerce module. The required zero-legacy cutover is governed by
[`docs/architecture/settings.md`](../../../../docs/architecture/settings.md).

## Verification

Baseline verification gates for the current module state:

- `cargo xtask module validate commerce`
- `cargo xtask module test commerce`
- `cargo test -p rustok-commerce admin_order_transport_returns_order_with_payment_and_fulfillment -- --exact`
- `cargo test -p rustok-commerce storefront_graphql_customer_and_order_queries_match_customer_owned_read_path -- --exact`
- `cargo test -p rustok-order order_tax_lines_insert_without_provider_id_use_region_default -- --exact`

Note: when changing runtime wiring or transport contracts, targeted parity tests must be run
for checkout, REST/GraphQL transport and split-module integration in addition to the baseline gate commands.

## Related documents

- [Implementation plan](./implementation-plan.md) — current roadmap for ecommerce family development, Medusa-style REST transport, channel-aware commerce over `rustok-channel` and responsibility extraction into separate modules.
- [RusTok vs Medusa comparison](../../../../docs/research/medusa-vs-rustok-architecture.md)
- [Admin UI package](../admin/README.md)
- [Storefront UI package](../storefront/README.md)

### Checkout & Compensation Architecture Specifications

- [Checkout Compensation Cart Context](./checkout-compensation-cart-context.md)
- [Checkout Compensation Inventory Context](./checkout-compensation-inventory-context.md)
- [Checkout Compensation Public Envelope Safety](./checkout-compensation-public-envelope-safety.md)
- [Checkout Fulfillment Stage Context](./checkout-fulfillment-stage-context.md)
- [Checkout Order Compensation Error Safety](./checkout-order-compensation-error-safety.md)
- [Checkout Order Stage Context](./checkout-order-stage-context.md)
- [Checkout Payment Compensation Error Safety](./checkout-payment-compensation-error-safety.md)
- [Checkout Payment Stage Context](./checkout-payment-stage-context.md)
- [Storefront Checkout Completion Command Error Safety](./storefront-checkout-completion-command-error-safety.md)
- [Storefront Checkout HTTP Diagnostic Safety](./storefront-checkout-http-diagnostic-safety.md)
- [Storefront Checkout Runtime Error Safety](./storefront-checkout-runtime-error-safety.md)
- [Storefront Payment Collection Command Error Safety](./storefront-payment-collection-command-error-safety.md)
- [Storefront Shipping Option Command Error Safety](./storefront-shipping-option-command-error-safety.md)
- [Storefront Request Context Regression](./storefront-request-context-regression.md)

### Admin Diagnostic & Transport Error Safety Specifications

- [Admin Checkout Operation Diagnostic Safety](./admin-checkout-operation-diagnostic-safety.md)
- [Admin GraphQL Error Safety](./admin-graphql-error-safety.md)
- [Admin GraphQL Transport Error Safety](./admin-graphql-transport-error-safety.md)
- [Admin Order Change Client Transport Error Safety](./admin-order-change-client-transport-error-safety.md)
- [Admin Order Change Native Error Safety](./admin-order-change-native-error-safety.md)
- [Admin Order Mutation Diagnostic Safety](./admin-order-mutation-diagnostic-safety.md)
- [Admin Order Read Diagnostic Safety](./admin-order-read-diagnostic-safety.md)
- [Admin Post Order Read Diagnostic Safety](./admin-post-order-read-diagnostic-safety.md)
- [Admin Product Diagnostic Safety](./admin-product-diagnostic-safety.md)
- [Admin Promotion Client Transport Error Safety](./admin-promotion-client-transport-error-safety.md)
- [Admin Promotion Native Error Safety](./admin-promotion-native-error-safety.md)

### GraphQL Query & Port Error Safety Specifications

- [GraphQL Order Read Port](./graphql-order-read-port.md)
- [GraphQL Query Cart Read Error Safety](./graphql-query-cart-read-error-safety.md)
- [GraphQL Query Channel Error Safety](./graphql-query-channel-error-safety.md)
- [GraphQL Query Customer Error Safety](./graphql-query-customer-error-safety.md)
- [GraphQL Query Payment Error Safety](./graphql-query-payment-error-safety.md)
- [GraphQL Query Pricing Error Safety](./graphql-query-pricing-error-safety.md)
- [GraphQL Query Region Error Safety](./graphql-query-region-error-safety.md)
- [Public Port Error Safety](./public-port-error-safety.md)
- [Tenant Locale Owner Cutover](./tenant-locale-owner-cutover.md)

## Current state

- `rustok-commerce` remains the umbrella/root module for the ecommerce family and holds orchestration, transport and the remaining uncut parts of the domain.
- The main REST contract lives on `/store/*` and `/admin/*`; legacy `/api/commerce/*` has been removed from the live route tree and OpenAPI.
- On the admin surface, besides product management, there are already paginated order transport (`GET /admin/orders`, `GET /admin/orders/{id}`), explicit order lifecycle routes (`mark-paid`, `ship`, `deliver`, `cancel`), list/detail/lifecycle routes for `payment-collections`, `refunds`, `fulfillments`, order-change preview/apply/cancel (`/admin/orders/{id}/changes`, `/admin/order-changes*`) and return decision tree (`POST /admin/orders/{id}/returns/decision`) with `return_only/refund/exchange/claim`, plus a manual post-order `create fulfillment` route with typed `items[]`.
- GraphQL surface is preserved and uses the same application services as REST; for admin commerce there is parity on order/payment/fulfillment/order-change queries, including list read-path for `paymentCollections`, `fulfillments` and `orderChanges`, lifecycle mutations, `createOrderChange`, `createOrderReturnDecision` (`return_only/refund/exchange/claim`) and manual `createFulfillment`, while the storefront surface now includes `storefrontRegions`, `storefrontShippingOptions`, `storefrontCart`, `createStorefrontCart`, `updateStorefrontCartContext`, cart line-item lifecycle, `storefrontMe`, customer-owned `storefrontOrder`, `createStorefrontPaymentCollection`, `completeStorefrontCheckout`, as well as pricing-facing read helpers `storefrontPricingChannels`, `storefrontActivePriceLists(channelId, channelSlug)`, `storefrontPricingProduct` and `adminPricingProduct` for module-owned fallback surfaces.
- `storefrontCatalogSearchOptions` preserves the existing filter values and labels, and includes `name` and `parentId` for [Product category navigation](../../rustok-product/docs/category-locale-contract.md#storefront-category-options). Attribute options are unchanged.
- Generic catalog roots `product` / `storefrontProduct` should now be treated only as a catalog-authoritative surface: their `variants.prices` remains a compatibility snapshot without explicit currency/region/price-list/channel resolution and is not considered a pricing source of truth alongside dedicated pricing roots.
- Removed the raw native Cart checkout/promotion provider implementations and the old mutable snapshot executor. The prepared snapshot is a read-only materialization; only the admitted atomic handle can prepare bound checkout context. Cached checkout data is exact-tenant/cart scoped and the bound lifecycle adapter refuses unprepared begin or context writes.
- Cart pricing observation and the existing storefront/checkout/promotion contracts now also come from the defining Cart ports. The native borrowed DB lock and verified rows remain in Cart; binding authorized guest evidence cannot refresh a stale priced observation. The single platform money kernel is neutral, not a Cart-local currency table. Selected host runtime composition and transactional Cart settlement remain open.
- Commerce now uses Cart's defining portable response, lifecycle, line/marketplace, checkout snapshot and pricing observation DTOs. The same pure hypothetical context/shipping patch feeds both Commerce quotes and native Cart's guarded transaction. Storefront/checkout commands, shipping/runtime composition and native transactional participants remain the next Cart migration slices; there is no second Cart owner.
- The Marketplace reversal observer consumes the defining portable Payment callback context, normalized event, typed apply error and selected carrier. Exact provider/delivery/replay identity is checked before selected Payment reads; bounded failures preserve the native journal recovery path. Historical processed-event journal paging and operator retry select the independent Payment read port. The worker proves each source page before filtering; the operator proves exact saved event identity before resetting failure. The duplicate direct adapter sweep has been removed. Commerce has no production dependency on the native Payment runtime.
- Payment read and command carriers are defined in `rustok-payment-ports`; mounted REST/GraphQL and storefront select one owner authority for each independent capability. The obsolete native admin Payment handlers have been removed; absent commands cannot fall back to a local Payment executor. Checkout execution, compensation, admission and first collection binding consume the selected portable contracts; Marketplace paid/reversal financial reads also use the selected Payment admin projection. Processed-event snapshot is portable; event observer and journal recovery paths remain native migration work.
- `apps/server` remains a thin host layer: routes, OpenAPI and schema composition, without duplication of commerce business logic.
- Cart snapshot already stores storefront context (`region_id`, `country_code`, `locale_code`, `selected_shipping_option_id`, `customer_id`, `email`, `currency_code`) and channel snapshot (`channel_id`, `channel_slug`); the same channel snapshot is now carried over into order transport on checkout.
- The shared storefront add-to-cart workflow snapshots the tax class and seller from the selected Product projection. Buyer metadata can carry notes and other custom fields. The workflow discards buyer-supplied tax, seller, and pricing overrides before calling Cart.
- The checkout flow uses `checking_out`, reuse payment collection and recovery semantics for repeated storefront requests.
- The platform already passes `ChannelContext` through `rustok-api` and `apps/server`, and `commerce` has started using this layer as a real storefront input: `/store/*` and storefront GraphQL now verify the active Channel identity independently of module policy, and catalog/shipping visibility can be restricted with a metadata-based allowlist by `channel_slug`.
- Storefront product detail, cart mutation path and checkout validation now consider not only channel-aware product and shipping option visibility, but also available inventory by stock locations visible for the current `channel_slug`; stale cart no longer passes checkout with a hidden product or with stock already unavailable for the channel. Direct and staged checkout share the Product owner's strict visibility predicate for Product metadata, including malformed historical/remote projections. A mixed valid/invalid list, malformed container, duplicate or oversized list cannot be admitted by dropping invalid entries; only absent visibility or an explicit empty list is unrestricted. Shipping options and Inventory location policy retain their own existing interpretation. Source regression authored, unrun.
- Staged reservation admission refreshes the saved Channel per still-planned line, not once per cart. Confirmed reservation replays do not acquire a new Channel dependency. A typed admission failure retains its bounded code; transient failures retry and permanent refusals require reconciliation rather than treating an uncheckpointed Inventory owner outcome as absent. This is not a distributed transaction fence. The disposition regression is authored, unrun.
- For shipping profiles, the metadata-backed baseline is no longer the sole source of truth: `commerce` now has a typed registry `shipping_profiles` + `ShippingProfileService`, and `products.shipping_profile_slug` and `product_variants.shipping_profile_slug` now live as typed persistence with backward-compatible normalization in metadata.
- The product catalog surface additionally exposes first-class `shipping_profile_slug`, the shipping option surface exposes first-class `allowed_shipping_profile_slugs`, and the admin/storefront write-path now validates these references against the active typed shipping-profile registry.
- Cart and checkout are now also deliverability-aware: line items, `cart_shipping_selections`, order line items and fulfillment metadata store canonical language-agnostic seller identity (`seller_id`); cart delivery grouping and shipping selection do not use `seller_scope` as a fallback, cart response returns seller-aware `delivery_groups[]`, cart context/checkout accept typed `shipping_selections[]`, and checkout creates `fulfillments[]` with one entry per delivery group with typed `fulfillment.items[]`.
- The post-order admin create path now also relies on typed `fulfillment.items[]`: manual follow-up fulfillments validate `order_line_item_id` against the order, prevent exceeding remaining quantity, maintain seller-aware delivery-group boundary and propagate the same invariant to REST/GraphQL.
- Admin lifecycle transport is no longer coarse-only for fulfillments: `ship` and `deliver` can now accept item-level quantity adjustments, `fulfillment.items[]` return `shipped_quantity` / `delivered_quantity` together with language-agnostic audit trail in metadata, and explicit post-order recovery actions `reopen` / `reship` have been added on top; the free-form `delivered_note` remains a typed field rather than being duplicated in JSON audit.
- Legacy single-group contract is preserved only as a compatibility shortcut: `selected_shipping_option_id`, singular `shipping_option_id` and singular `fulfillment` are only filled for carts with one delivery group.
- Preflight validation in checkout now fires before side effects: stale shipping-profile snapshot, missing per-group selection or incompatible shipping option release the `checking_out` lock and do not create payment/order artifacts.
- Admin REST and admin GraphQL now also have a typed shipping-option management surface: `list/show/create/update/deactivate/reactivate` for shipping options over `FulfillmentService`, including `allowed_shipping_profile_slugs` and lifecycle via `active`.
- Admin REST and admin GraphQL now also have a typed shipping-profile management surface: `list/show/create/update/deactivate/reactivate` over `ShippingProfileService`, so compatibility rules no longer live only in metadata or service helpers.
- The module-owned admin UI package `rustok-commerce/admin` no longer holds product CRUD or shipping-option UI and has been narrowed to typed shipping-profile registry, aggregate cart promotions and post-order operator surfaces.
- The module-owned admin UI package `rustok-fulfillment/admin` has taken shipping-option lifecycle and compatibility UX under the ownership boundary of the `fulfillment` module.
- The module-owned admin UI package `rustok-customer/admin` has taken customer list/detail/create/update UX under the ownership boundary of the `customer` module and uses native Leptos server functions instead of a new umbrella transport.
- The module-owned admin UI package `rustok-region/admin` has taken region list/detail/create/update UX under the ownership boundary of the `region` module and uses native Leptos server functions over `RegionService`.
- The module-owned storefront UI package `rustok-region/storefront` has taken public region discovery UX under the ownership boundary of the `region` module, using native Leptos server functions with a GraphQL selected path over `storefrontRegions`.
- The module-owned storefront UI package `rustok-product/storefront` has taken published catalog discovery UX under the ownership boundary of the `product` module, using native Leptos server functions over `CatalogService` and preserving GraphQL as the storefront selected path.
- The module-owned storefront UI package `rustok-pricing/storefront` has taken public pricing atlas UX under the ownership boundary of the `pricing` module, using native Leptos server functions over `PricingService` and preserving GraphQL storefront contract as fallback.
- The module-owned storefront UI package `rustok-cart/storefront` has taken storefront cart inspection UX and safe decrement/remove line-item actions under the ownership boundary of the `cart` module, using native Leptos server functions over `CartService` and preserving GraphQL storefront contract as fallback.
- The aggregate storefront UI package `rustok-commerce/storefront` no longer duplicates catalog/pricing discovery and has been reduced to an aggregate checkout workspace: it shows effective storefront context, checkout state by `?cart_id=` and the remaining aggregate actions for seller-aware delivery-group shipping selection, `payment collection` and `complete checkout`, while discovery/edit surfaces already live in split storefront packages.
- A minimal multivendor foundation has been established in ecommerce: the product create/update contract now accepts nullable `seller_id`, grouping and ownership validation rely on `seller_id`, and seller display data is no longer persisted as a source of truth in ecommerce storage.
- The module-owned admin UI package `rustok-order/admin` has taken order list/detail/lifecycle UX under the ownership boundary of the `order` module.
- The module-owned admin UI package `rustok-inventory/admin` has taken inventory visibility and stock-health UX under the ownership boundary of the `inventory` module; the inventory-owned native read path is the only admin read transport, the former commerce GraphQL adapter has been removed, and set/adjust/reserve/release quantity and check-availability flows use an inventory-owned native write/validation surface without a GraphQL selected path.
- The module-owned admin UI package `rustok-pricing/admin` has taken pricing visibility and sale-marker UX under the ownership boundary of the `pricing` module, keeping the transport gap explicitly documented.
- Publishable UI packages for admin/storefront live inside the module and are connected by host applications through manifest-driven composition.

## Near-term roadmap

- The UI split is already underway and the storefront-side phase is also advanced: product admin route lives in `rustok-product/admin`, shipping options have moved to `rustok-fulfillment/admin`, customer operations have moved to `rustok-customer/admin`, order operations have moved to `rustok-order/admin`, inventory visibility and targeted stock/reservation/availability actions have moved to `rustok-inventory/admin`, pricing visibility has moved to `rustok-pricing/admin`, region CRUD has moved to `rustok-region/admin`, public region discovery has moved to `rustok-region/storefront`, published catalog discovery has moved to `rustok-product/storefront`, public pricing atlas has moved to `rustok-pricing/storefront`, storefront cart inspection and safe decrement/remove actions have moved to `rustok-cart/storefront`, `rustok-commerce-admin` has been left for shipping-profile registry, aggregate cart promotions and post-order operator surfaces, and `rustok-commerce-storefront` now holds the aggregate checkout workspace with seller-aware delivery-group shipping selection.
- The next step is no longer about grouping, basic fulfillment-item model, manual create path or partial ship/deliver baseline: stricter delivery audit trail, explicit `reopen` / `reship` semantics and the initial refund slice are already completed, so what remains is transport publication for the return decision tree and a broader post-order OMS surface (`exchanges/claims/order changes`).
- The cross-cutting track `Marketplace Foundations` is now active in parallel with phases `7-12`: the nearest scope is limited to stable `seller_id`, seller-owned product/catalog ownership contract and seller-aware cart/order/fulfillment grouping without seller portal, payouts, commissions and disputes.
- Then we move to Pricing 2.0: channel-aware price resolution, price lists, rules and promotions.
- After that we extract tax, post-order flows and provider SPI.

## Event contracts

- [Event flow contract (central)](../../../../docs/architecture/event-flow-contract.md)

## FFA core/transport/ui slice

Slice 10.6 fixes the structural shape `core_transport_ui`: admin and storefront received framework-agnostic `core.rs` helpers, module-owned `transport.rs` facades and explicit Leptos render adapters `admin/src/ui/leptos.rs` / `storefront/src/ui/leptos.rs`. Crate roots now only connect module layers and re-export `CommerceAdmin` / `CommerceView`; covered flows go through the transport facade rather than raw `api::*` functions.


## Product Shipping Profile admission

Commerce directly depends on the ORM-free `rustok-product-ports` package for Product schema read/write DTOs, Media maintenance and Shipping Profile contracts. Mounted GraphQL/REST use selected schema and Media capabilities, not local database queries. The normal/build Commerce graph excludes Product runtime: catalog capabilities and the native Inventory transaction reference are selected by host composition. Product remains a development fixture. See the [native cutover plan](implementation-plan.md#commerce--product-native-inventory-transaction-cutover-phase-2).

Commerce implements Product's neutral ProductShippingProfilePort using the typed active
Shipping Profile registry. Product invokes it inside first receipt execution, before its
write transaction, not as a REST/GraphQL preflight. Completed receipts replay without a
profile lookup. Initial Variant overrides are included. Provider failures are sanitized;
unknown/inactive is authoritative NotFound, while storage/configuration is unavailable.
The host-selected embedded Product owner receives this capability; external Product owners must implement their own admission. This is not a
distributed transaction or ongoing reference hold. See the [Product write boundary](../../rustok-product/docs/write-boundary.md#receipt-aware-shipping-profile-admission).
Runtime/build/mounted transport verification remains open.


## Diagnostic and authenticated-scope hardening (2026-10-18)

Product HTTP handlers reject mismatched tenant/auth/request actor scopes before reads,
receipt admission or writes. Media maintenance delegates to the same rule while retaining
its existing public denial code. Authenticated Product admin owner-port reads preserve upstream correlation IDs; anonymous storefront Product reads use fresh opaque owner-call UUIDs (see the continuation below).
Storefront order access similarly validates authenticated scope before customer/owner IO,
propagates trusted request correlation/locale/channel and permission claims, and never
uses an order UUID as a diagnostic correlation ID. Forbidden remains authorization denial,
not validation. Shipping-option profile helper errors use static public messages and
bounded identifier-presence/count diagnostics; owner validation detail and raw causes do
not reach the public envelope or the mapper log. These are source contracts, not runtime
certification. Source guards track current Product/Order port boundaries rather than
removed direct service calls or broad umbrella error variants.


## Storefront Product HTTP policy (2026-10-19)

Mounted Product list/detail share a static presentation policy. **Forbidden now returns
403 and Conflict 409 instead of the prior generic 500**; missing/invisible Product
remains 404. Mapper diagnostics are bounded and owner-call correlations are opaque.
See the [contract and migration note](./public-port-error-safety.md#storefront-product-http-policy-continuation-2026-10-19).
Source guards/format checks pass; four Rust scenarios are unrun and compilation,
mounted execution, tracing capture and integration remain open.

## Current shipment continuation

The [shipment source handoff](implementation-plan.md#shipment-stock-provenance-source-evidence)
records the selected O preparation, F-owned lifecycle/recovery and I-owned native provenance
contract. This is ordinary Product step-8 development, not an activated audit or a readiness
promotion. The same handoff records the targeted replay/provider/outcome/budget corrections and
defensive canonical request-scope checks. The scoped `order_inventory_reservation_test`
target passed all 41 tests on SQLite, including both directions of the
shipment-restoration/return-restock overlap and same-identity replay without a
second stock event. The opt-in PostgreSQL 17.12 test exercises the embedded
Inventory transaction in both lock orders and verifies that the losing operation
adds no stock, receipt, or event. It observes lock waits with `pg_blocking_pids`;
no external Inventory provider is enabled or verified.

With `RUSTOK_COMMERCE_TEST_POSTGRES_URL` pointing to a disposable UTF-8 PostgreSQL
database, run:

```sh
cargo test --locked -p rustok-commerce --test order_inventory_reservation_test postgres_shipment_restoration -- --ignored
```

## Native physical stock outbox

The [source continuation](implementation-plan.md#native-stock-outbox-continuation-source-evidence)
records Inventory-owned canonical invalidation on the physical transaction, with no C/host
publisher. The added 16 Rust/10 Node cases are unrun. Search's source refetch path is traced;
relay durability, generic Index, reservation notifications and full step 8 remain unverified.

### Completed checkout cancellation stock boundary

The mounted Order cancellation command routes verified completed checkouts through embedded
Inventory on PostgreSQL and SQLite. The saved plan, exact adopted allocations, Order status,
Commerce journal and outbox remain correlated. Commerce sets its release checkpoint in the same
transaction, so the old triggers skip only that order while unmarked and incomplete cancellations
continue to work. Payment and Fulfillment are still outside Order's local transaction.

Scope checks:

```sh
cargo test --locked -p rustok-commerce --test inventory_service_test checkout_cancellation
cargo test --locked -p rustok-commerce --test inventory_service_test postgres_checkout_cancellation -- --ignored
```

The opt-in test uses `RUSTOK_COMMERCE_TEST_POSTGRES_URL` on a disposable database and checks the
actual PostgreSQL migration/trigger behavior. See the
[Order cancellation ADR](../../../../DECISIONS/2026-10-21-order-cancellation-orchestration.md)
for the deployment boundary. MySQL retains its legacy release path.
