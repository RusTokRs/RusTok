# Module split into Core and Optional

- Date: 2026-02-19
- Status: Accepted & Implemented

## Context

In the current architecture, the `RusToKModule` trait does not distinguish between infrastructure modules (which must always be active) and domain/optional modules (which a tenant can enable/disable via `ModuleLifecycleService`).

This leads to several problems:

1. `rustok-tenant`, `rustok-rbac`, `rustok-index` implement `RusToKModule` but are not registered in `build_registry()` — their health status is invisible, and on_enable/on_disable hooks are not called.
2. `ModuleLifecycleService::toggle_module()` theoretically allows disabling `content`, on which `blog` and `forum` depend, if `dependencies()` are not filled.
3. There is no machine-readable way to distinguish what is core from what is an optional extension.

## Decision

Introduce a `ModuleKind` field in the `RusToKModule` trait:

```rust
pub enum ModuleKind {
    Core,     // always active, toggle forbidden
    Optional, // managed per-tenant via ModuleLifecycleService
}

pub trait RusToKModule {
    fn kind(&self) -> ModuleKind {
        ModuleKind::Optional  // safe default
    }
}
```

Modules with `ModuleKind::Core` are registered in `ModuleRegistry` in a separate `core_modules` bucket. `ModuleLifecycleService::toggle_module()` returns `ToggleModuleError::CoreModuleCannotBeDisabled` when attempting to disable them.

### Current platform membership (2026-12-27)

The required platform modules are the fourteen entries declared as required in
`modules.toml`: modules, auth, cache, channel, email, index, search, outbox,
events, iggy_connector, tenant, rbac, translation and backup. Backup follows
the [Core Backup and offline restore decision](./2026-12-26-core-backup-and-offline-restore.md). They cannot be removed from the platform
composition or disabled for a tenant. Translation is a platform capability even
for a single-locale tenant; manual workflows and locale handling never require AI.
RBAC and owner policies still apply.

`required` governs deployment membership; `ModuleKind::Core` governs tenant
lifecycle protection. For ordinary modules these agree. Deployment extensions
(`runtime = "extension"`) are a distinct composition scope: AI and Iggy are
optional at deployment scope, and runtime handles/workers are globally active
when selected. They must not be disabled by a tenant toggle. AI is not part of
the required platform kernel, and removing it from the deployment selection
also removes the AI/Translation bridge. The regular tenant toggle and native
membership workflows must not claim deployment-extension support they do not have.

Other domain modules remain optional, subject to their dependency constraints.
The canonical manifest and generated module topology document list current
membership; support crates that are not `RusToKModule` are not tenant modules.

## Consequences

**Positive:**
- Explicit boundary between infrastructure and domain.
- Health endpoint `/health/modules` will now display Tenant, RBAC, Index.
- `toggle_module()` becomes safe: it is impossible to accidentally disable the core.
- Documentation and tooling can automatically build dependency graphs.

**Negative:**
- Small Breaking Change in the `RusToKModule` trait — all implementations must get `fn kind()` (with Optional as the default, this is non-breaking for existing modules).
- Requires updating `ModuleRegistry` and `ModuleLifecycleService`.

**Follow-up:**
- Keep the manifest, module topology, runtime registry and both operator clients synchronized.
- Verify full kernel mutation rejection and deployment-extension removal across the production build and UI paths.
