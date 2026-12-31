# rustok-pricing-admin

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI package for the `rustok-pricing` module.

## Responsibilities

- Exposes the pricing operations admin root view used by `apps/admin`.
- Keeps pricing visibility, price-health UX, and base-price operator actions inside the pricing-owned package.
- Participates in manifest-driven admin composition through `rustok-module.toml`.
- Uses native `#[server]` functions as the default admin transport and keeps the existing `rustok-commerce` GraphQL facade in parallel behind the module-owned `admin/src/transport.rs` facade.
- Exposes operator-side effective price inspection for `currency + optional region_id + optional price_list_id + optional quantity` without moving pricing ownership back into the host app.
- Resolves active tenant-scoped price lists through the canonical Pricing read port,
  including bootstrap and ID-only/slug-only channel completion, so operators select
  owner projections without mixing an explicit channel with the host's selector half.
- Exposes normalized `discount_percent` on effective prices and variant price rows so sale math is available as typed read-side metadata instead of being inferred ad hoc in the host app.
- Exposes a module-owned variant-price write path for base rows and active `price_list_id` overrides, including quantity-tier authoring via `min_quantity` / `max_quantity`.
- Rejects invalid write-side scope identifiers such as malformed `price_list_id` instead of silently falling back to the base row.
- Extends that variant-price write path with optional `channel_id` / `channel_slug` so pricing operators can author channel-scoped base rows and channel-scoped active `price_list` overrides inside the pricing boundary instead of inferring scope from display data. The UI now resolves those scopes from the `rustok-channel` read model through a selector instead of asking operators to type raw IDs or slugs.
- Exposes a typed percentage-discount preview/apply flow for the canonical row in the current scope, including channel-scoped base rows and selected active `price_list` overrides, so operators can author simple sale adjustments without mutating quantity tiers.
- Exposes a selected-price-list rule editor so active `price_list` records can carry a typed percentage fallback rule when no explicit override row exists.
- Exposes active `price_list` channel-scope authoring and keeps existing override rows aligned with the updated list scope, using the same channel selector contract.
- Re-resolves the active `price_list` selector from the currently selected effective `channel` context, so operator-side overlay selection and rule editing do not drift from the explicit channel override shown in the toolbar.
- Keeps selector/bootstrap parity even in degraded transport mode by reusing commerce GraphQL pricing helper fields for `available_channels` and context-aware active `price_list` options when native `#[server]` functions are unavailable.
- Keeps pricing-detail parity in that same degraded mode by reading `adminPricingProduct` from the commerce GraphQL facade, including raw scoped price rows and `effective_price` for the explicit `currency/price_list/channel/quantity` context.
- Validates pricing resolution context consistently before GraphQL selected-path execution and inside native `#[server]` handlers with the same contract as `PricingService`: `currency_code` must be a three-letter ASCII code, `quantity` must be at least `1`, `region_id`, `price_list_id`, or `quantity` require explicit currency, and malformed explicit `channel_id` is rejected instead of falling back to host context.
- Accepts deep links with query `id=` and prefilled resolution context so
  neighboring module-owned UIs can land directly on a specific pricing detail view.
- Links back to the product admin module with the same stable product `id` so
  pricing operators can return to catalog ownership without deriving identity
  from localized titles, handles, vendors, or other display fields.
- Ships package-owned `admin/locales/en.ftl` and `admin/locales/ru.ftl` bundles declared through `[provides.admin_ui.i18n]`.
- Keeps Leptos render/bind code in `admin/src/ui/leptos.rs`; `admin/src/lib.rs` only wires modules and re-exports `PricingAdmin`.

## Entry Points

- `PricingAdmin` - root admin view rendered from the host admin registry.

## Interactions

- Consumed by `apps/admin` via manifest-driven `build.rs` code generation.
- Reads tenant-scoped pricing detail and writes base rows, percentage discount adjustments, active price-list overlays, selected active `price_list` rules, and channel scope for both rows and active lists through `rustok-pricing` runtime services over native `#[server]` functions; the parallel `rustok-commerce` GraphQL facade now also exposes admin pricing write mutations for variant-price updates, typed discount preview/apply, and selected active `price_list` rule/scope updates. The current effective `price_list_id` and operator-supplied `channel_id` / `channel_slug` now scope discount preview/apply to the canonical row for that exact override boundary.
- Reads the effective UI locale from `UiRouteContext.locale`; pricing detail and editor context resolve localized product copy against that host-owned locale and only fall back when that locale is missing.
- Native price-list, variant-price and discount handlers use `HostRuntimeContext` DB access and its typed `TransactionalEventBus` handle; the package has no host-framework runtime dependency.

## Documentation

- [CRATE_API.md](CRATE_API.md)
- See [platform docs](../../../../docs/index.md).


## Authoritative quote read continuation (2026-10-29)

Effective prices use the bounded canonical Pricing batch port, retaining source-row /
rule provenance, normalized context and resolution time on both selected transports.
The public atlas uses real owner coverage (`storefrontPricingCatalog`), not fabricated
SKU counts/currency defaults or a product-detail waterfall. Raw base/scoped rows are
inspection data and do not replace an absent contextual quote. Selector URLs are
encoded by the shared query primitive; a missing channel selector means the current
host channel, not an implicit global preview.

Source-only: no tests, Rust compilation, mounted or browser execution are certified.
Durable Pricing write receipts/CAS and list-change event completeness remain pending
in the [owner plan](../docs/implementation-plan.md). Product's real sparse-axis buyer
selection, quantity refresh and cart-context handoff remain a separate next block.


The 2026-10-30 recheck routes native bootstrap/active-list discovery through the same
canonical list projection as GraphQL, retains trusted request correlation/actor claims,
and refuses inconsistent tenants or contradictory channels. Selector regression source
is extended but unrun; the [owner recheck](../docs/implementation-plan.md#targeted-recheck-2026-10-30)
records static checks separately from required runtime evidence.


## Native fixture profile

SSR tests that include Commerce's owner test support declare its Flex
generation-schema, Tax adapter and the Fulfillment Admin / Inventory
shipment port dependencies explicitly as dev dependencies. The shared
fixture's typed native composition must compile independently. These
dependencies do not require production Pricing Admin to link
the Commerce fixture or its storage owners.
