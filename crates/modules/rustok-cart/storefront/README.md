# rustok-cart-storefront

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos storefront UI package for the `rustok-cart` module.

## Responsibilities

- Exposes the module-owned storefront cart route used by `apps/storefront`.
- Shows cart read-side state, line items, and delivery-group snapshots from the Cart boundary. For native reads and additions, Commerce supplies shipping options through the host-selected Channel and Fulfillment ports; digital-only carts do not need those shipping reads.
- Shows typed adjustment totals, language-neutral source identity, adjustment `scope`, and sanitized
  metadata from the cart boundary instead of collapsing everything into summary-only counters.
- Supports safe cart-owned line-item decrement and remove actions without taking over checkout orchestration,
  while repricing line items through the pricing resolver on quantity change.
- Uses native Leptos `#[server]` calls for monolith/hydrate builds through `HostRuntimeContext` and keeps GraphQL as the headless/CSR selected path. Native operations on a cart use the host-selected `CartStorefrontPort`; a missing provider is an explicit failure, not permission to construct a local adapter.
- Keeps cart UI policy and display/view-model mapping in a framework-agnostic `core/` layer and keeps Leptos rendering in `ui/leptos.rs`, routing actions through a thin `transport` facade.
- Links to the Commerce checkout for an active, non-empty cart only when
  Commerce is enabled. Cart does not collect contact or payment details or
  manufacture order references; completion is reported by the Order owner.

## Entry Points

- `CartView` - root storefront view re-exported from `ui::leptos` and rendered from the host storefront slot registry.
- `CartClient`, `BuyerCartController`, `CartCapability` and `use_buyer_cart` - shared host-mounted buyer, policy and lifecycle boundary.
- `core::view_model` helpers re-exported from `core` - framework-agnostic display mapping for cart summary, adjustments, delivery groups, and line items.
- `transport::fetch_cart` - thin UI-facing facade for build-profile-selected cart reads, while preserving core validation errors without retry.
- `transport::decrement_line_item` - thin UI-facing facade for safe line-item decrement with the same validation-vs-selected-path policy.
- `transport::remove_line_item` - thin UI-facing facade for safe line-item removal with the same validation-vs-selected-path policy.
- `transport/{native_server_adapter,graphql_adapter}.rs` internals - native `#[server]` and GraphQL adapter calls behind the selected-path facade.

## Interactions

- Consumed by `apps/storefront` via manifest-driven `build.rs` code generation.
- Reads guarded Cart owner ports through server functions, resolves DB/event bus handles from the host runtime context, and enforces customer-owned cart access with the host auth context.
- Stays compatible with locale-prefixed module routes via `UiRouteContext::module_route_base()`.
- Coexists with the `rustok-commerce` storefront/transport layer while checkout and shipping orchestration remain aggregate concerns.

A retained Auth session without a usable bearer (including access expiry or
required email verification) refuses Cart restoration and mutation. It is not
a confirmed guest session and must not select the guest checkpoint.
External Auth invalidation clears the old visible Cart/reference and inspection
scope without releasing the in-flight operation reservation or deleting its
uncertainty checkpoint. A same-owner identity notification closes the drawer;
external invalidation still requires a full reload. Source regressions remain unrun.

## Documentation

- See [CRATE_API.md](CRATE_API.md) for full contract specification.
- See [platform docs](../../../../docs/index.md).

## Checkout navigation

The mounted host supplies the Commerce route. The drawer puts **Proceed to Checkout** above
**View cart** only for a confirmed, active, nonempty Cart and appends that Cart ID to the
locale-aware checkout route. The link does not make a checkout request; Commerce restores and
validates the selected Cart independently. Other Cart mounts can omit the route.

## Product buyer lifecycle

A mounted `CartClient` supplies its drawer opener on the shared controller.
`open_confirmed_drawer` opens only a current, confirmed, nonempty Cart; it
does not issue a new read or write. Consumers without the mounted drawer can
still handle the outcome of their own Cart operation.

`CartClient` mounts a single Cart-owned controller, modal and landing bridge; the host injects
that controller into Product with its current tenant, locale, module capability and guarded URL
callbacks. The Product selection callback returns the actual host-merged URL, or `None` if it
cannot persist under the current verified quote context; public quotes and selection remain
independent of Cart availability. `use_buyer_cart` fences owner reads and writes against capability,
auth, route and restore generations. Writes and synchronous inspect/reset share one operation
reservation; a dropped operation poisons that owner rather than implying cancellation. A count is
published only for a current, confirmed, valid owner projection;
missing or uncertain is unknown, not zero. Native/GraphQL create/add use the Commerce workflow
and guarded Cart ports; restore is an owner read, not repricing. Known original-scope references
and pending hints are preserved conservatively, including across token rotation by session lineage.
See the [Cart plan](../docs/implementation-plan.md#product-buyer-continuation-2026-10-30).
This source is not yet validated by locked native/WASM or mounted-service tests. Hints are not
server receipts, a cross-tab lock, proof of cancellation or an exactly-once protocol.


The mounted Cart drawer keeps confirmed line items separate from the pinned
order summary. It displays the owner's decimal strings without re-rounding and
requires an explicit Remove action for a line with one unit. The drawer keeps
its full-cart link; it does not take over checkout orchestration or retry
an unconfirmed command.

## Known Limitations / Pending Implementation

- Product step-8 Cart add now passes the Inventory owner explicitly into the shared Commerce
  workflow. Stock is probed for combined same-SKU demand in the canonical quote channel, not
  inferred from Product's global stock numbers; UUID/quantity mismatches and owner failure/timeout
  refuse before line insertion. Native, REST and GraphQL currently compose the in-process owner;
  this does not certify selected remote Inventory or reserve stock. SSR Cargo/lock dependency
  updates are manual, not resolver/compiler evidence. The
  [Commerce plan](../../rustok-commerce/docs/implementation-plan.md#product-downstream-continuation-2026-10-30)
  retains remaining owner/mounted/concurrency gates; regression sources are unrun.

- Quantity/decrement/remove now share the guarded Cart observation contract. Native decrement
  uses Commerce's selected-owner workflow, not raw CartService writes or native price math.
  Target-only removal preserves the original quantity and can reduce larger historical carts;
  it cannot authorize repricing. The shared native owner-error envelope is static and asks the
  user to inspect before retrying. These source changes do not provide durable replay/receipts,
  atomic context patch + repricing, remote execution or live authorization-revocation proof.

Native buyer routes resolve the authenticated Customer through the host-selected read
port used by Commerce. A guest cart does not require Customer; an unavailable owner
or an unrelated tenant/user projection does not silently acquire guest access.
