# rustok-cache-admin

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI package for the `rustok-cache` module.

## Responsibilities

- Exposes the cache deployment and diagnostics root view used by `apps/admin`.
- Keeps cache diagnostics and read-only deployment status inside the module-owned package.
- Participates in manifest-driven admin composition through `rustok-module.toml`.
- Implements the FFA (Fluid Frontend Architecture) three-layer split (`core`, `transport`, `ui/leptos` + `i18n`).
- Keeps framework-agnostic DTO transformation, diagnostics view models, and display labels in `src/core.rs` (0 framework dependencies).
- Ships package-owned `admin/locales/en.ftl` and `admin/locales/ru.ftl` bundles declared through `[provides.admin_ui.i18n]` and accessed via `rustok-ui-i18n`.
- Uses dual-path transport in `src/transport.rs` (native server adapter for monolith SSR/hydrate + GraphQL client for CSR/headless).
- Keeps Leptos render/bind code in `src/ui/leptos.rs`; `src/lib.rs` only wires modules and re-exports `CacheAdmin`.

## Entry Points

- `CacheAdmin` - root admin view rendered by `apps/admin`.

## Interactions

- Consumed by `apps/admin` mounted at `/cache`.
- Reads deployment status and diagnostics through the published Cache service using the selected transport.
- Reads effective UI locale from `UiRouteContext.locale` passed by the host.

## Documentation

- See [CRATE_API.md](CRATE_API.md) for full contract specification.
- See [platform docs](../../../../docs/index.md).
