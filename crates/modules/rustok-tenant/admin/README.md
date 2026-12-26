# rustok-tenant-admin

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI package for the `rustok-tenant` module.

## Responsibilities

- Exposes the tenancy overview used by `apps/admin`.
- Keeps tenant-specific runtime visibility inside the module package.
- Participates in the manifest-driven admin UI composition path through `rustok-module.toml`.
- Uses authenticated native Leptos server functions for the overview and tenant language settings.
- Mounts Root administration after browser authentication. The panel calls
  the current Root REST authority with the routed tenant credential and hides
  itself on admission denial. In multi-tenant mode it lists and provisions
  tenants, pauses or resumes customers, and reads and changes optional native
  module grants. An unconfirmed grant can be retried with its original CAS
  revision and command UUID.
- Reads the shared Tenant locale policy and allows Tenant managers to add, rename, enable, disable, and choose a default language. A rename changes the labels, not the locale code. Hiding a locale does not remove any content translations. This does not depend on the optional Translation workspace.
- If a save cannot be confirmed, the panel blocks new edits until the operator
  retries the exact outstanding command or reloads to check the current policy.
  In-page retry preserves the original payload, expected revision and key. It
  requires the same verified tenant, user and server session and never runs
  automatically. Definitive validation/conflict responses release the attempt
  and refresh the view; a successful retry also refreshes the current policy.

## Entry Points

- `TenantAdmin` - root admin page component for the module.

## Interactions

- Consumed by `apps/admin` via manifest-driven `build.rs` code generation.
- Mounted by the Leptos admin host under `/modules/tenant`.
- The native module list reads availability and its source badge from one
  owner-resolved policy snapshot, without separately querying tenant overrides
  or the active module manifest. It requires separate Modules read authority;
  a reader without it still sees the current Tenant overview. Root operations
  use their own current-session check independently of the tenant-local
  overview and the host operator console.

## Documentation

- [CRATE_API.md](CRATE_API.md)
- See [platform docs](../../../../docs/index.md).
