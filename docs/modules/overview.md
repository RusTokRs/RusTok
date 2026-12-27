---
id: doc://docs/modules/overview.md
doc_type: current_contract
status: current
owner: platform-architecture
canonical_for:
  - module-topology
derived_from:
  - modules.toml
language: markdown
---
# Module Platform Overview

This document captures the current modular model of RusToK without mixing
architectural roles and technical packaging.

Central docs in `docs/modules/` describe the platform map, taxonomy and composition
rules, but do not replace the local docs of the components themselves.

For a new integration, start with the [operation and its owner](../architecture/overview.md#contract-first-fluid-architecture).
Check the [authoring profile](./module-authoring.md#select-an-extension-profile)
before inferring any runtime access from package membership.

## Base Model

For platform modules, there are only two categories:

- `Core`
- `Optional`

The selected build manifest defines module membership. The tables below
show the stock [modules.toml](../../modules.toml). The [Digital Case build](module-presets-plan.md#current-pilot-and-digital-case)
selects Digital Keys, Accounting, Flex, Media and the DigiSeller adapter alongside Core.

It is important to distinguish:

- Platform module — a crate declared in a composition manifest that belongs to the `Core` or `Optional` runtime taxonomy;
- Support/library crate — a shared dependency or infrastructure layer that lives in `crates/` but is not a platform module;
- Capability extension — a deployment-scoped runtime capability declared with `runtime = "extension"` and composed globally when compiled.

## Accepted target: functional presets

The [Module presets ADR](../../DECISIONS/2026-12-08-module-presets.md) retains only Core and Optional. AI is intended to be Optional and default-selected, with Alloy independently opt-in and default-off. Iggy Connector is Core; running a broker is opt-in. Functional presets are combinable selection aids; Pages and Page Builder remain Optional. The generated topology below describes the current implementation, including the still-existing extension packaging and lifecycle protections. The safe cutover, dependency closure, installer, surface controls and demo data are tracked in the separate [Module Presets and Installation Plan](module-presets-plan.md). No runtime change is implied by this link.

## Documentation Sources of Truth

- Root `README.md` of the component in English captures the public contract:
  `Purpose`, `Responsibilities`, `Entry points`, `Interactions`;
- Local `docs/README.md` in English captures the live runtime/module/app contract;
- Local `docs/implementation-plan.md` in English captures the live development plan;
- Central docs in `docs/modules/` tie this picture together and must not
  duplicate local documents line by line.

## Where to Look in the Code

- Platform module composition: `modules.toml`
- Runtime registry: `apps/server/src/modules/mod.rs`
- Manifest foundation: `crates/libs/rustok-manifest`
- Host manifest wiring: `apps/server/src/modules/manifest/`
- Base module contracts: `crates/libs/rustok-core/src/module.rs`
- `Core` / `Optional` taxonomy: `crates/libs/rustok-core/src/registry.rs`

## Platform Modules

<!-- @generated:module-topology-begin -->
### Core

| Slug | Crate | Depends on |
|---|---|---|
| `modules` | `rustok-modules` | — |
| `auth` | `rustok-auth` | — |
| `cache` | `rustok-cache` | — |
| `channel` | `rustok-channel` | — |
| `email` | `rustok-email` | — |
| `index` | `rustok-index` | — |
| `search` | `rustok-search` | — |
| `outbox` | `rustok-outbox` | — |
| `events` | `rustok-events-module` | — |
| `iggy_connector` | `rustok-iggy-connector` | — |
| `tenant` | `rustok-tenant` | — |
| `rbac` | `rustok-rbac` | — |
| `translation` | `rustok-translation` | — |
| `backup` | `rustok-backup` | — |

### Optional

| Slug | Crate | Depends on |
|---|---|---|
| `content` | `rustok-content` | — |
| `tax` | `rustok-tax` | — |
| `cart` | `rustok-cart` | `tax`, `region`, `fulfillment` |
| `customer` | `rustok-customer` | — |
| `product` | `rustok-product` | `taxonomy` |
| `product_relations` | `rustok-product-relations` | `product` |
| `brand` | `rustok-brand` | `product` |
| `product_bundles` | `rustok-product-bundles` | `product` |
| `profiles` | `rustok-profiles` | `media`, `social_graph`, `taxonomy` |
| `social_graph` | `rustok-social-graph` | `index`, `events` |
| `reactions` | `rustok-reactions` | `events` |
| `groups` | `rustok-groups` | — |
| `region` | `rustok-region` | — |
| `pricing` | `rustok-pricing` | `product`, `region` |
| `inventory` | `rustok-inventory` | `events`, `product` |
| `order` | `rustok-order` | — |
| `payment` | `rustok-payment` | — |
| `fulfillment` | `rustok-fulfillment` | — |
| `commerce` | `rustok-commerce` | `cart`, `product`, `region`, `pricing`, `inventory`, `order`, `payment`, `fulfillment` |
| `accounting` | `rustok-accounting` | — |
| `moderation` | `rustok-moderation` | — |
| `blog` | `rustok-blog` | `content`, `events`, `taxonomy`, `channel` |
| `forum` | `rustok-forum` | `content`, `events`, `media`, `taxonomy` |
| `notifications` | `rustok-notifications` | — |
| `newsletter` | `rustok-newsletter` | `email` |
| `comments` | `rustok-comments` | — |
| `pages` | `rustok-pages` | `content`, `events`, `page_builder` |
| `navigation` | `rustok-navigation` | `channel` |
| `forms` | `rustok-forms` | `email` |
| `page_builder` | `rustok-page-builder` | — |
| `taxonomy` | `rustok-taxonomy` | `events` |
| `media` | `rustok-media` | — |
| `seo` | `rustok-seo` | `content` |
| `workflow` | `rustok-workflow` | — |
| `alloy` | `alloy` | — |
| `flex` | `flex` | — |
| `docs` | `rustok-docs` | `flex` |
| `messenger` | `rustok-messenger` | — |
| `party` | `rustok-party` | — |
| `deal` | `rustok-deal` | — |
| `billing` | `rustok-billing` | — |
| `finance` | `rustok-finance` | — |
| `calls` | `rustok-calls` | — |
| `calendar` | `rustok-calendar` | — |
| `tasks` | `rustok-tasks` | — |
| `automation` | `rustok-automation` | `workflow` |

### Capability Extensions

| Slug | Crate | Runtime | Required |
|---|---|---|---|
| `ai` | `rustok-ai` | `extension` | false |
<!-- @generated:module-topology-end -->

Capability extensions are deployment-scoped, globally active when compiled and are
not tenant-toggled through the regular `Core` / `Optional` module lifecycle.

## Marketplace build opt-in

The [Marketplace composition](../../modules.marketplace.toml) adds these
modules to the standard server. Tenant enablement remains a separate choice.

| Slug | Crate | Dependencies |
|---|---|---|
| `marketplace_seller` | `rustok-marketplace-seller` | `events` |
| `marketplace_listing` | `rustok-marketplace-listing` | `marketplace_seller`, `product` |
| `marketplace_allocation` | `rustok-marketplace-allocation` | `order`, `marketplace_seller`, `marketplace_listing` |
| `marketplace_commission` | `rustok-marketplace-commission` | `marketplace_allocation` |
| `marketplace_balance` | `rustok-marketplace-balance` | `marketplace_commission`, `accounting` |
| `marketplace_payout` | `rustok-marketplace-payout` | `marketplace_balance` |
| `marketplace` | `rustok-marketplace` | `marketplace_seller`, `marketplace_listing`, `marketplace_allocation`, `marketplace_commission`, `marketplace_balance`, `marketplace_payout` |

## What Lives Next to Modules

Not every crate in `crates/` is a platform module.

### Shared Libraries

- `rustok-core`
- `rustok-api`
- `rustok-events`
- `rustok-storage`
- `rustok-test-utils`
- `rustok-commerce-foundation`

### Infrastructure and Support Crates

- `rustok-iggy`
- `rustok-iggy-connector`
- `rustok-telemetry`
- `rustok-mcp`

This is why "any crate in `crates/`" cannot be automatically equated with a platform module.

When changing ownership, runtime contract or component boundaries, first
update local docs of that component, then `overview.md`, `registry.md`,
`_index.md` and other central registry docs.

## UI Composition Policy

If a module provides UI, that UI must remain module-owned:

- Leptos UI surfaces are published through `admin/` and `storefront/` sub-crates;
- Next.js UI surfaces are published through packages in `apps/next-admin/packages/*` and
  `apps/next-frontend/packages/*`;
- Host applications mount these UI surfaces through manifest-driven wiring, not
  through hard-coded module-specific branches.

The [optional integration UI contract](../UI/module-package-architecture.md#optional-integrations-inside-module-editors)
governs capability controls embedded in module editors.

## Alloy, Flex and Capability Extensions

`alloy` and `flex` are capability-oriented in product meaning, but both are declared
in `modules.toml` and participate in `ModuleRegistry` as regular optional modules.

AI is Optional in preset selection. The manifest's `runtime = "extension"`
describes runtime packaging. The current runtime retains Core lifecycle
protection for provider handles and workers until the rollout cutover. Editor
operations follow their effective tenant policy and integration settings.
[Preset and lifecycle decision](../../DECISIONS/2026-12-08-module-presets.md)

`rustok-mcp` remains an infrastructure/support capability and is not declared as a
platform module in `modules.toml`.

## Related Documents

- [Module and Application Registry](./registry.md)
- [Module Documentation Index](./_index.md)
- [Module Platform Crate Registry](./crates-registry.md)
