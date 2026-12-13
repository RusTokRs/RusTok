# rustok-search-admin

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md) |
> [Public API Contract](CRATE_API.md)

Leptos admin UI package for the `rustok-search` module.

## Responsibilities

- Exposes the search admin root view used by `apps/admin`.
- Keeps search-specific admin UX inside the module package.
- Participates in the manifest-driven UI composition path through `rustok-module.toml`.
- Keeps the crate root wiring-only: `src/lib.rs` declares `core`, `transport`, and `ui`, while `src/ui/leptos.rs` owns the Leptos render adapter for `SearchAdmin`.
- Provides a scaffold for overview, playground, engines, dictionaries, and analytics pages.
- Keeps preview, analytics summary/table row, diagnostics card, lagging/consistency diagnostics, dictionaries table row presentation, and dictionaries mutation request construction in framework-agnostic core helpers so the Leptos layer only renders prepared fields and host click/delete/submit actions.

## Entry Points

- `SearchAdmin` — root admin page component for the module.

## Interactions

- Consumed by `apps/admin` via manifest-driven `build.rs` code generation.
- Mounted by the Leptos admin host under `/modules/search`.
- Uses shared `UiRouteContext` so nested module-owned pages stay host-agnostic.
- Consumes the host-provided effective locale from `UiRouteContext.locale`; package-owned strings live in `admin/locales/en.ftl` and `admin/locales/ru.ftl`.
- Declares its package-owned translation bundles in `rustok-module.toml` through `[provides.admin_ui.i18n]`.
- Uses build-profile-selected native Leptos `#[server]` functions for bootstrap, preview, diagnostics, dictionaries, analytics, settings, and rebuild flows. The native adapter reads its DB and optional `TransactionalEventBus` through `rustok_api::HostRuntimeContext`, without a host-framework runtime dependency.
- Keeps the existing GraphQL transport as a parallel fallback path; native server functions do not replace `/api/graphql`.

## Playground delivery

Standalone scriptless SSR uses the shared `rustok-forms-leptos::DocumentForm`
and field controls to render a native GET form at the mounted playground
route and executes the same preview request builder through GraphQL. Both modes
consume the typed Search route keys: `q`, `channel_id`, `entity_types`,
`source_modules`, `statuses`, `category_ids`, `attribute_code`, `attribute_values`,
`attribute_min`, `attribute_max`, `sort_attribute_code`, `sort_desc`,
`ranking_profile`, `preset`, and `run_preview=1` (explicit empty-query submission).
Interactive submits replace the complete filter selection in the URL; external
URL changes restore it and supersede older requests. Attribute values or bounds
without an attribute code are rejected rather than discarded. Server validation
remains authoritative. Preset lookup failure does not disable manual entry in
document mode. Result, error and busy state are bound to the verified Auth
generation in interactive mode. Compilation, mounted/browser verification and
local regression execution remain pending.

## Documentation

- [CRATE_API.md](CRATE_API.md) — Public API contract, FFA view-models, and capability bindings.
- See [platform docs](../../../../docs/index.md).
