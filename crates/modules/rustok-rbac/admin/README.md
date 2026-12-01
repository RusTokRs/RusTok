# rustok-rbac-admin

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI adapter package for the `rustok-rbac` module.

## Responsibilities

- Exposes the RBAC runtime overview and tenant-persisted role catalog used by `apps/admin`.
- Keeps RBAC-specific visibility inside the module package.
- Participates in the manifest-driven admin UI composition path through `rustok-module.toml`.
- Keeps the admin surface in FFA shape: Leptos-free `core.rs`, module-owned `transport/` facade, and explicit `ui/leptos.rs` render adapter.
- Uses native Leptos `#[server]` functions for the bootstrap surface; this Rust overview is a documented native-only single-adapter state; Next.js uses the existing GraphQL operator contract. Read projection parity is shared by the owner; native mutation parity remains pending.

## Entry Points

- `RbacAdmin` - re-exported root admin page component for the module.
- `src/core.rs` - framework-agnostic view-model and error formatting helpers.
- `src/transport/` - native server-function bootstrap facade.
- `src/ui/leptos.rs` - Leptos render/bind adapter.

## Interactions

- Consumed by `apps/admin` via manifest-driven `build.rs` code generation.
- Mounted by the Leptos admin host under `/modules/rbac`; role catalog ownership remains in this package.
- Shows the admitted permission snapshot, canonical owner permission catalog and persisted role grants, including explicitly marked inactive grants. Read admission matches GraphQL (`settings:read` or `users:read`); an unavailable composed policy reader fails closed.

## Documentation

- [CRATE_API.md](CRATE_API.md)
- See [platform docs](../../../../docs/index.md).
