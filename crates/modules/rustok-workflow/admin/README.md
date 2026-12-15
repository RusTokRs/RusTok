# rustok-workflow-admin

> **For contributors and AI agents - read before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI package for the `rustok-workflow` module.

## Responsibilities

- Exposes the workflow admin root view used by `apps/admin`.
- Keeps workflow-specific admin UI inside the module boundary instead of `apps/admin`.
- Keeps status/table/template presentation rules in framework-agnostic `src/core.rs` so future host adapters can reuse the same view-model mapping without depending on Leptos runtime.
- Participates in manifest-driven host composition through `rustok-module.toml`.

## Entry Points

- `WorkflowAdmin` - root admin page component re-exported from `src/ui/leptos.rs`.
- `src/core.rs` - framework-agnostic FFA slice for workflow row view-models, status presentation, template category styling, and template-name normalization.
- `src/transport/mod.rs` - thin module-owned build-profile-selected transport facade for native `#[server]` and GraphQL paths.
- `src/transport/native_server_adapter.rs` - native server-function adapter that consumes host-provided `rustok_api::HostRuntimeContext`, not a host-wide `AppContext`.
- `src/ui/leptos.rs` - Leptos-only render adapter; crate root only wires modules and re-exports `WorkflowAdmin`.
- `rustok-module.toml [provides.admin_ui]` advertises `leptos_crate`, `route_segment`, `nav_label`, and manifest-driven nested subpages such as `templates`.

## Interactions

- Consumed by `apps/admin` via manifest-driven `build.rs` code generation.
- Mounted by the Leptos admin host under `/modules/workflow` and `/modules/workflow/templates` through the generic module page route contract.
- Leptos adapter uses shared auth and the module-owned transport facade, which preserves the existing GraphQL adapter as fallback.
- Uses shared `UiRouteContext` to branch between overview and templates without `apps/admin` knowing workflow-specific routes.
- Temporarily links workflow rows back to the legacy `/workflows/:id` detail flow until the full editor also moves behind the module-owned contract.
- Passes the complete filtered workflow list to DataGrid for numbered navigation
  or infinite scrolling,
  sticky headers and column edges, result selection and CSV export. The CSV
  includes the displayed name, status, failure count and update time. A
  browser-local layout is scoped to the authenticated operator and tenant.

## Documentation

- [CRATE_API.md](CRATE_API.md)
- See [platform docs](../../../../docs/index.md).
