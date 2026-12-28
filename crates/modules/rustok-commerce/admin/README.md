# rustok-commerce-admin

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI package for the `rustok-commerce` module.

## Responsibilities

- Exposes the commerce admin root view used by `apps/admin`.
- Acts as the commerce-owned shipping-profile registry plus cart-promotion operator surface while ecommerce UI ownership is split by module boundaries.
- Keeps the typed shipping-profile registry and aggregate cart-promotion orchestration inside the commerce package.
- Provides native `#[server]` transport helpers for operator-side cart promotion preview/apply over `CartService`, even while the package UI remains focused on shipping-profile ownership.
- Routes shipping-profile, promotion, and order-change operations through the subdomain files under `admin/src/transport/`; shipping-profile form state/draft policy, promotion/order-change command preparation, optional filter normalization, badge presentation classes, shipping-profile summary, cart-promotion display fallbacks, cart-adjustment view-models, and order-change resolution summary mapping live in the subdomain files under `admin/src/core/`, so the Leptos surface does not call raw `api::*` operations or own parsing/policy helpers for covered flows.
- Publishes the post-order change operator surface for exchange/claim order changes. SSR list/cancel select only the public Order ports; apply shares the Commerce-owned orchestration with GraphQL/REST, including Payment refund admission and canonical receipt replay. Native Order is dev-only. Missing or withdrawn host capabilities and invalid tenant/module context refuse before owner execution.
- Uses the shared Rust design-system input and buttons for the read-only checkout reconciliation journal and queue. Enter a checkout operation UUID or select one from the queue to view its journal.
- Participates in the manifest-driven admin composition path through `rustok-module.toml`.
- No longer carries product CRUD; that catalog UI now lives in `rustok-product/admin`.
- Ships package-owned `admin/locales/en.ftl` and `admin/locales/ru.ftl` bundles declared through `[provides.admin_ui.i18n]`.

- Keeps Leptos render/bind code in `admin/src/ui/leptos.rs`; `admin/src/lib.rs` only wires modules and re-exports `CommerceAdmin`.

## Entry Points

- `CommerceAdmin` - root admin view rendered from the host admin registry.

## Interactions

- Consumed by `apps/admin` via manifest-driven `build.rs` code generation.
- Uses the `rustok-commerce` GraphQL contract plus native `#[server]` functions and shared auth hooks from `rustok-auth-ui`.
- Coexists with `rustok-product-admin` and `rustok-fulfillment-admin` during the current UI split while other ecommerce admin slices still move to their module-owned packages.
- Consumes `shippingProfiles`, `shippingProfile`, `createShippingProfile`, `updateShippingProfile`, `deactivateShippingProfile`, and `reactivateShippingProfile`.
- Consumes `orderChanges`, `applyOrderChange`, and `cancelOrderChange` for post-order operator actions instead of duplicating exchange/claim rules in the UI package.
- Reuses `rustok-cart::CartService` for typed cart-promotion preview/apply transport with `orders:read` / `orders:update` permission gates instead of introducing a promotion-specific storage path.
- Native order-change and cart-promotion adapters use `HostRuntimeContext` for DB access and its typed `TransactionalEventBus` handle for order lifecycle writes; the package has no host-framework runtime dependency.
- Should remain compatible with the host `/modules/{module_slug}` contract and generic shell.
- Reads the effective UI locale from `UiRouteContext.locale`; package-local translations must stay aligned with the host locale contract.

## Documentation

- See [CRATE_API.md](CRATE_API.md) for full contract specification.
- See [platform docs](../../../../docs/index.md).


## Native fixture profile

SSR owner tests use `rustok-test-utils` directly as a dev dependency.
Their synthetic write scenarios select `mock_non_durable_event_bus` with
the explicit compatibility feature; the mock cannot prove Outbox commit
or delivery. No runtime dependency on the test utility is introduced.
The active SSR adapter's order-change lifecycle test composes the real
Order owner test schema and native Flex binding through explicit dev
dependencies; the previous non-SSR source branch was unreachable for SSR
tests. Other historical tests in that branch are not treated as executed.
