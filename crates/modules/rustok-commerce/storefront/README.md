# rustok-commerce-storefront

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos storefront UI package for the `rustok-commerce` module.

## Responsibilities

- Exposes the commerce storefront root view used by `apps/storefront`.
- Routes storefront checkout orchestration through `storefront/src/transport.rs`; route/query shell state lives in `storefront/src/core.rs` while native server functions and the parallel GraphQL path stay behind the build-profile-selected transport facade.
- Keeps only aggregate storefront handoff UX that still spans multiple ecommerce modules.
- Participates in the manifest-driven storefront composition path through `rustok-module.toml`.
- Uses native Leptos `#[server]` calls to expose effective storefront context plus aggregate checkout workspace state from host request/tenant/channel wiring without a package-level framework dependency.
- Acts as the remaining storefront orchestration surface while read-side ownership already lives in split commerce modules.

- Keeps Leptos render/bind code in `storefront/src/ui/leptos.rs`; `storefront/src/lib.rs` only wires modules and re-exports `CommerceView`.

## Entry Points

- `CommerceView` - checkout workspace rendered from the host storefront slot registry.
- `ShopHome` - locale-aware `/shop` section overview. It links to the Product catalog
  without duplicating Product ownership or changing checkout. The host admits it
  only with Commerce and Product enabled for the active tenant and channel.
  A visible Pages Shop assignment replaces the default Product merchandising
  blocks while leaving the catalog link and the optional host-provided Product
  search form available; a publication read failure
  shows a retry instead of quietly replacing a possibly assigned landing. Each enabled site language has a
  canonical `/{locale}/{segment}` from Commerce settings. The default-language
  bare address and the built-in `shop` paths temporarily redirect there; shop
  language links use each target's canonical path. URL changes do not rename the
  website root, Product routes, or checkout.

## Interactions

- Consumed by `apps/storefront` via manifest-driven `build.rs` code generation.
- Uses host-provided locale plus native `#[server]` extraction of `RequestContext` and `TenantContext`.
- Remains the aggregate storefront hub while `rustok-region/storefront`, `rustok-product/storefront`, `rustok-pricing/storefront`, and `rustok-cart/storefront` own module-specific storefront surfaces.
- Owns the remaining checkout workspace for delivery-group shipping selection, `payment collection` reuse, and `complete checkout` actions over `?cart_id=`.
- Reprices cart line items after shipping-selection and checkout context updates so checkout pricing stays aligned with the pricing resolver.
- Reprices cart line items before `payment collection` creation and `complete checkout` to avoid stale pricing when price lists or quantity tiers are active.
- Carries typed checkout adjustment rows through the checkout workspace, including `scope` and
  sanitized metadata for cart/order snapshots, without owning promotion display labels or localized labels.
- Keeps checkout-context, delivery-selection, payment-collection, and other cross-domain orchestration concerns out of the host app.
- Should remain compatible with the host storefront slot and generic module page contract, including locale-prefixed routes via `UiRouteContext::module_route_base()`.

## Documentation

- See [CRATE_API.md](CRATE_API.md) for full contract specification.
- See [platform docs](../../../../docs/index.md).

The checkout embeds the Order-owned contact and address form. Contact details
are required; the address is required only if the confirmed Cart has delivery
groups. Drafts are kept in the current mounted checkout, not browser storage.

The Leptos checkout route retains the first Order command for the current cart
across workspace refreshes. A retry after an unconfirmed reply reuses its
idempotency key while that route remains mounted. Reload or unmount recovery
remains with the checkout owner; an unconfirmed reply is not a cancellation.

After Order returns a confirmed result, Commerce composes the module-owned
Order receipt and, when enabled, the Payment status. The receipt does not
depend on a fresh read of the closed cart or trigger a new payment.

Before completion, the checkout embeds the Payment-owned status card and
collection action only when Payment is enabled. It shows the owner's state,
not internal identifiers or payment methods that the storefront cannot execute.
