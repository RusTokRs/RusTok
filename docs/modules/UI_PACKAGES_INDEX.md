---
id: doc://docs/modules/UI_PACKAGES_INDEX.md
kind: project_overview
language: markdown
last_verified_snapshot: snap_jsonl_00000021
source_language: markdown
status: verified
---
# Module UI Packages Documentation

This document provides navigation to module-owned UI surfaces and captures only
the current contract layer. It does not replace the local docs of the modules themselves and does not
duplicate their runtime/UI details.

## Basic Rule

- UI packages belong to the module itself, not to the host application;
- Leptos admin/storefront UI surfaces are published through `admin/` and
  `storefront/` sub-crates inside the module crate;
- Next.js host applications only mount module-owned UI surfaces and must not
  become their canonical owner;
- The source of truth for UI wiring lives in `rustok-module.toml`, the local
  `README.md` and `docs/README.md` of the module itself.

## What Counts as a UI Package

For a platform module, a UI surface is considered correctly structured if there is:

- Root `README.md` of the module in English;
- Local `docs/README.md` in English;
- Local `docs/implementation-plan.md` in English;
- `rustok-module.toml` with correct `[provides.admin_ui]` and/or
  `[provides.storefront_ui]` if the module actually provides UI;
- `admin/Cargo.toml` and/or `storefront/Cargo.toml` if such UI is declared in
  manifest wiring.

The mere presence of an `admin/` or `storefront/` folder is not considered proof of
integration. The canonical source of truth here is only manifest wiring.

## Runtime Contract for UI Packages

- Leptos module-owned UI uses the host-provided locale contract and does not
  invent its own locale fallback chain;
- For internal Leptos data layer, `#[server]` functions are used by default,
  while GraphQL remains the target parallel transport contract. Current single-adapter
  packages are valid only as documented module-local exceptions;
- Next.js hosts work through server/API contracts and do not duplicate module-owned
  domain logic in the application;
- Host applications are responsible only for mount/wiring/navigation, not for
  ownership of module UI functionality.
- In `apps/next-admin`, module-owned navigation does not live in core nav: each Next UX package
  is registered from `apps/next-admin/packages/*` or mounted `@rustok/*-admin`,
  receives `moduleSlug` through the registry and is hidden if the module is not enabled for the tenant.
  This preserves the scenario where a tenant uses only `blog`, without showing product/commerce UX.

## Where to Look

### General Contract

- [`rustok-module.toml` Contract](./manifest.md)
- [Module and Application Registry](./registry.md)
- [Module Documentation Index](./_index.md)
- [Module Documentation Template](../templates/module_contract.md)

### UI and Host Applications

- [UI Overview](../UI/README.md)
- [GraphQL and Leptos Server Functions](../UI/graphql-architecture.md)
- [Storefront Contract](../UI/storefront.md)
- [Admin ↔ Server Quick Start](../UI/admin-server-connection-quickstart.md)
- **Module UI Package Guides** (read when working on `admin/` or `storefront/` sub-crates):
  - [Architecture Guide](../UI/module-package-architecture.md) — FFA, `core/transport/ui` split, Dioxus-readiness
  - [Implementation Guide](../UI/module-package-implementation.md) — file structure, internal crates, i18n, forbidden patterns
  - [Verification Guide](../UI/module-package-verification.md) — verification commands, common errors

### Local Application Docs

- [Admin Documentation](../../apps/admin/docs/README.md)
- [Storefront Documentation](../../apps/storefront/docs/README.md)
- [Next Admin Documentation](../../apps/next-admin/docs/README.md)
- [Next Frontend Documentation](../../apps/next-frontend/docs/README.md)

## Module UI Examples

### Core/Admin Surfaces

- `rustok-cache` admin UI: [README](../../crates/modules/rustok-cache/admin/README.md)
- `rustok-channel` admin UI: [README](../../crates/modules/rustok-channel/admin/README.md)
- `rustok-index` admin UI: [README](../../crates/modules/rustok-index/admin/README.md)
- `rustok-outbox` admin UI: [README](../../crates/modules/rustok-outbox/admin/README.md)
- `events` admin UI: [README](../../crates/modules/rustok-events-module/admin/README.md);
  the sibling Next package is
  `apps/next-admin/packages/events`.
- `iggy_connector` admin UI:
  [README](../../crates/modules/rustok-iggy-connector/admin/README.md); the sibling
  Next package is `apps/next-admin/packages/iggy-connector`.
- `rustok-auth` admin UI: [README](../../crates/modules/rustok-auth/admin/README.md), fast boundary gate `npm run verify:auth:admin-boundary`
- `rustok-tenant` admin UI: [README](../../crates/modules/rustok-tenant/admin/README.md)
- `rustok-rbac` admin UI: [README](../../crates/modules/rustok-rbac/admin/README.md)

### Optional/Admin Surfaces

- Digital Keys accounting workspace: [Leptos package](../../crates/modules/rustok-digital-key/admin/README.md)
  and [Next Admin package](../../apps/next-admin/packages/digital-key/README.md).

- `rustok-notifications` admin UI: [README](../../crates/modules/rustok-notifications/admin/README.md)
- `rustok-marketplace-listing` admin UI: [README](../../crates/modules/rustok-marketplace-listing/admin/README.md)
- `rustok-groups` admin UI: [README](../../crates/modules/rustok-groups/admin/README.md)
- `rustok-product` admin UI: [README](../../crates/modules/rustok-product/admin/README.md)
- `rustok-product-relations` admin UI: [README](../../crates/modules/rustok-product-relations/admin/README.md)
- `rustok-brand` admin UI: [README](../../crates/modules/rustok-brand/admin/README.md)
- `rustok-product-bundles` admin UI: [README](../../crates/modules/rustok-product-bundles/admin/README.md)
- Ecommerce admin UI routes `rustok-product` <-> `rustok-pricing` support
  stable deep links through product `id`; display fields are not used as identity.
- `rustok-fulfillment` admin UI: [README](../../crates/modules/rustok-fulfillment/admin/README.md)
- `rustok-customer` admin UI: [README](../../crates/modules/rustok-customer/admin/README.md)
- `rustok-region` admin UI: [README](../../crates/modules/rustok-region/admin/README.md)
- `rustok-order` admin UI: [README](../../crates/modules/rustok-order/admin/README.md)
- `rustok-inventory` admin UI: [README](../../crates/modules/rustok-inventory/admin/README.md)
- `rustok-pricing` admin UI: [README](../../crates/modules/rustok-pricing/admin/README.md)
- `rustok-commerce` admin UI: [README](../../crates/modules/rustok-commerce/admin/README.md)
- `rustok-marketplace-seller` admin UI: [README](../../crates/modules/rustok-marketplace-seller/admin/README.md)
- `rustok-page-builder` admin UI: [README](../../crates/modules/rustok-page-builder/admin/README.md)
- `rustok-pages` admin UI: [README](../../crates/modules/rustok-pages/admin/README.md)
- `rustok-seo` admin UI: [README](../../crates/modules/rustok-seo/admin/README.md)
- `rustok-blog` admin UI: [README](../../crates/modules/rustok-blog/admin/README.md)
- `rustok-forum` admin UI: [README](../../crates/modules/rustok-forum/admin/README.md)
- `rustok-search` admin UI: [README](../../crates/modules/rustok-search/admin/README.md)
- `rustok-media` admin UI: [README](../../crates/modules/rustok-media/admin/README.md)
- `rustok-comments` admin UI: [README](../../crates/modules/rustok-comments/admin/README.md)
- `rustok-forms` admin UI: [README](../../crates/modules/rustok-forms/admin/README.md)
- `rustok-messenger` admin UI: [README](../../crates/modules/rustok-messenger/admin/README.md)
- `rustok-automation` admin UI: [README](../../crates/modules/rustok-automation/admin/README.md)
- `rustok-workflow` admin UI: [README](../../crates/modules/rustok-workflow/admin/README.md)
- `rustok-translation` admin UI:
  [README](../../crates/modules/rustok-translation/admin/README.md). The
  manifest-mounted six-tab Leptos workbench and matching Next package share
  the typed 32-operation native/GraphQL contract, versioned glossary and
  Translation Memory workflows, and URL-owned `tab`, `glossary_id`, and
  `memory_entry_id` selection.

- `rustok-party` admin UI: [README](../../crates/modules/rustok-party/admin/README.md)
- `rustok-deal` admin UI: [README](../../crates/modules/rustok-deal/admin/README.md)
- `rustok-billing` admin UI: [README](../../crates/modules/rustok-billing/admin/README.md)
- `rustok-finance` admin UI: [README](../../crates/modules/rustok-finance/admin/README.md)
- `rustok-calls` admin UI: [README](../../crates/modules/rustok-calls/admin/README.md)
- `rustok-calendar` admin UI: [README](../../crates/modules/rustok-calendar/admin/README.md)
- `rustok-tasks` admin UI: [README](../../crates/modules/rustok-tasks/admin/README.md)
### Optional/Storefront Surfaces

- `rustok-notifications` storefront UI: [README](../../crates/modules/rustok-notifications/storefront/README.md)
- `rustok-groups` storefront UI: [README](../../crates/modules/rustok-groups/storefront/README.md)
- `rustok-blog` storefront UI: [README](../../crates/modules/rustok-blog/storefront/README.md)
- `rustok-cart` storefront UI: [README](../../crates/modules/rustok-cart/storefront/README.md)
- `rustok-commerce` storefront UI: [README](../../crates/modules/rustok-commerce/storefront/README.md)
- `rustok-fulfillment` storefront UI: [README](../../crates/modules/rustok-fulfillment/storefront/README.md)
- `rustok-payment` storefront UI: [README](../../crates/modules/rustok-payment/storefront/README.md)
- `rustok-order` storefront UI: [README](../../crates/modules/rustok-order/storefront/README.md)
- `rustok-forum` storefront UI: [README](../../crates/modules/rustok-forum/storefront/README.md)
- `rustok-page-builder` storefront UI: [README](../../crates/modules/rustok-page-builder/storefront/README.md)
- `rustok-pages` storefront UI: [README](../../crates/modules/rustok-pages/storefront/README.md)
- `rustok-pricing` storefront UI: [README](../../crates/modules/rustok-pricing/storefront/README.md)
- `rustok-profiles` storefront UI: [README](../../crates/modules/rustok-profiles/storefront/README.md)
- `rustok-product` storefront UI: [README](../../crates/modules/rustok-product/storefront/README.md)
- Ecommerce storefront UI routes `rustok-product` <-> `rustok-pricing`
  preserve navigation context through `handle` and pricing query fields, and locale
  continues to be taken only from host `UiRouteContext`.
- Storefront product/pricing UI shows stable `seller_id` as seller boundary;
  `vendor` remains a merchandising/display label and is not used as identity.
- `rustok-region` storefront UI: [README](../../crates/modules/rustok-region/storefront/README.md)
- `rustok-search` storefront UI: [README](../../crates/modules/rustok-search/storefront/README.md)
- `rustok-seo` storefront UI: [README](../../crates/modules/rustok-seo/storefront/README.md)
- The entity owner hosts its SEO section. `rustok-seo-panel` provides shared
  Leptos widgets and transport helpers. `rustok-seo-admin` provides shared
  operator tools. [Current owner editor coverage](../../crates/modules/rustok-seo/docs/implementation-plan.md#owner-editor-cutover)

- `rustok-calls` storefront UI: [README](../../crates/modules/rustok-calls/storefront/README.md)
- `rustok-calendar` storefront UI: [README](../../crates/modules/rustok-calendar/storefront/README.md)
- `rustok-messenger` storefront UI: [README](../../crates/modules/rustok-messenger/storefront/README.md)

### UI Support Crates

Support sub-crates publish reusable components for composition into other
modules' surfaces or host compositions; they are declared as
`[provides.admin_support]` / `[provides.storefront_support]` and own no
route, slot, or navigation entry (see "UI Support Sub-crates" in the
[manifest contract](./manifest.md)).

- `rustok-comments` storefront support crate: [README](../../crates/modules/rustok-comments/storefront/README.md)
- `rustok-reactions` storefront support crate: [README](../../crates/modules/rustok-reactions/storefront/README.md)

### Large Capability/Admin Surfaces

These entries are visibility/scaffold references for large capability work. They are not
manifest-backed integration proof unless the capability crate also has `rustok-module.toml`
with `[provides.admin_ui]`; the manifest remains the canonical source for mounted UI.

- `rustok-ai` Leptos operator/admin UI: [README](../../crates/modules/rustok-ai/admin/README.md)
- `rustok-ai` Next.js operator/admin UI: `apps/next-admin/packages/rustok-ai/`

## What Not to Do

- Do not describe UI package contract only in `docs/modules/*` without updating
  local docs of the module itself;
- Do not duplicate module-owned UI in `apps/admin` or `apps/storefront`;
- Do not introduce package-local locale negotiation;
- Do not consider old installation and deployment instructions as the source of truth for current UI
  wiring.

## Related Documents

- [UI Packages Quick Start](./UI_PACKAGES_QUICKSTART.md)
- [Module Platform Overview](./overview.md)
- [Module Platform Crate Registry](./crates-registry.md)
### Next.js Admin Showcase

- `rustok-blog`: `apps/next-admin/packages/blog/`
- `rustok-forum`: `apps/next-admin/packages/forum/`
- `rustok-product`: `apps/next-admin/packages/rustok-product/` as the current Next UX package over GraphQL product read-side; `apps/next-admin/src/features/products/` remains only a registration shim.
- `rustok-search`: `apps/next-admin/packages/search/`
- `rustok-automation`: `apps/next-admin/packages/automation/`
- `rustok-workflow`: `apps/next-admin/packages/workflow/`
- `rustok-rbac`: `apps/next-admin/packages/rbac/`
- `rustok-email`: `apps/next-admin/packages/email/`
- `rustok-cache`: `apps/next-admin/packages/cache/`
- `rustok-events`: `apps/next-admin/packages/events/`

- `rustok-navigation`: [storefront README](../../crates/modules/rustok-navigation/storefront/README.md)
