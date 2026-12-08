# rustok-outbox-admin

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI package for the `rustok-outbox` module.

## Responsibilities

- Exposes the outbox relay overview used by `apps/admin`.
- Keeps outbox-specific runtime visibility inside the module package.
- Participates in the manifest-driven admin UI composition path through `rustok-module.toml`.
- Uses native Leptos `#[server]` functions for the bootstrap surface.

## Entry Points

- `OutboxAdmin` - root admin page component for the module.

## Interactions

- Consumed by `apps/admin` via manifest-driven `build.rs` code generation.
- Mounted by the Leptos admin host under `/modules/outbox`.
- Requests tenant-scoped counters through a read-only API capability provided
  by the server when Events admits Outbox. This UI package has no database
  driver or relay runtime dependency. Without that capability, diagnostics
  are unavailable; the UI does not open a queue or fall back to SQL.

## Documentation

- [CRATE_API.md](CRATE_API.md)
- See [platform docs](../../../../docs/index.md).

The page reports tenant-scoped SQL relay counters only. It displays an inactive
state when the host does not run that relay. See Events for the common delivery
route check, including the PostgreSQL journal and broker on Iggy.
