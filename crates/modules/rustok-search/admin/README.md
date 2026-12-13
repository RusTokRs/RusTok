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

Standalone scriptless SSR renders a native GET form at the mounted playground
route and executes nonblank `q` through GraphQL with tenant defaults. Advanced
filter controls require the interactive host and are not presented as working
in a scriptless document. Interactive route entry runs a query-only preview;
manual submit preserves full filter overrides and supersedes older requests.
The result, error and busy state are bound to the verified Auth generation.
Compilation, mounted/browser verification and local regression execution remain
pending. Full scriptless advanced filter delivery remains open.

## Documentation

- [CRATE_API.md](CRATE_API.md) — Public API contract, FFA view-models, and capability bindings.
- See [platform docs](../../../../docs/index.md).
