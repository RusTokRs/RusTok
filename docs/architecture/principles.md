---
id: doc://docs/architecture/principles.md
doc_type: current_contract
status: current
owner: platform-architecture
canonical_for:
  - architecture-principles
language: markdown
---
# Architecture Principles

The [architecture overview](./overview.md#contract-first-fluid-architecture)
explains the contract-first direction and the limits of current support.

## 1. RusToK is a Modular Monolith by Default

Define public operations before choosing implementations. Use direct calls
within an owner and typed contracts between owners. The default host
composes embedded providers. A verified profile may run independently.
Keep the contract, business behavior and authority intact when placement
changes. Publish explicit extension points for supported provider roles.
Use identical admission rules for built-in and independent contributors
within that scope.

## 2. Tenant Lifecycle Classification Is `Core` or `Optional`

For normal `runtime = "module"` entries in `modules.toml`, tenant lifecycle
classification has exactly two states:

- `Core` — required and not tenant-disableable;
- `Optional` — part of the selected build/runtime composition and eligible for
  tenant lifecycle policy.

`runtime = "extension"` is **not** a third `ModuleKind`. It is a separate
runtime-composition mode for deployment-scoped capability contributions that are
not materialized as tenant-toggled `ModuleRegistry` entries.

A support/capability crate that is not a manifest runtime entry has no tenant
lifecycle classification merely because it exists in the workspace.

## 3. Role, Tenant Lifecycle, Runtime Composition, and Packaging Are Separate

Four independent dimensions must not be collapsed into one label:

- **Architectural role:** domain module / capability / shared library / host / worker.
- **Tenant lifecycle:** `Core` / `Optional` for tenant-managed module entries,
  or not tenant-toggleable when the concept does not participate in tenant module
  lifecycle.
- **Runtime composition:** `module` / `extension` as declared by
  `modules.toml`.
- **Technical packaging:** Rust crate/package/binary.

It follows that:

- `crate != platform module`;
- `runtime = "extension" != ModuleKind::Optional/Core`;
- `ModuleRegistry != architectural taxonomy`;
- bootstrap/composition wiring != domain logic ownership.

## 4. Source of Truth for Platform Composition is `modules.toml`

The composition of platform modules, dependency graph and composition contract are defined
through `modules.toml`.

For a path module, this must be aligned with:

- `rustok-module.toml`
- Runtime registration
- Local docs
- Verification flow through `xtask`

## 5. Source of Truth for Documentation Lives in the Component

For every first-party component:

- Root `README.md` in English captures the public contract
- `docs/README.md` in English captures the live runtime/app/module contract
- `docs/implementation-plan.md` in English captures the live development plan

Central docs in `docs/` provide the map and navigation, but must not replace
local component docs.

## 6. Server is a Host, Not a Domain Logic Dump

`apps/server` owns:

- Transport layer
- Runtime wiring
- Auth/session integration
- RBAC enforcement path
- Operational endpoints

`apps/server` must not become a place for accumulating module-owned domain
logic if that logic already has an owning crate.

## 7. Write-side Correctness Over Convenience

Write-side operations must be:

- Transactional
- Tenant-safe
- RBAC-aware
- Consistent with the event contract

Cross-module events are published through a transactional path where
atomicity of write + event persistence is needed.

## 8. Read-side is Separated from Write-side

Read owner state directly when that answers the operation. Query Graph
in Index can select an approved strategy for a structured read. Search
owns ranked discovery. Cache and materialized copies require a real benefit
and explicit invalidation or repair. Neither becomes a new write authority.
Use [Events](./event-flow-contract.md) for required asynchronous effects.

## 9. UI Remains Module-owned

If a module provides UI:

- Leptos surfaces are published through `admin/` and `storefront/` sub-crates
- Host applications only mount surfaces through manifest-driven wiring
- Internal Leptos data layer uses `#[server]` functions by default
- GraphQL remains a parallel transport contract
- Locale is selected by the host/runtime layer, not by a package-local fallback chain

## 10. Capability Extensions Do Not Create a Third Tenant Module Kind

Capability/support crates such as `alloy`, `rustok-mcp`, `rustok-ai`,
`rustok-telemetry`, and `flex` are classified by their actual manifest/runtime
contract, not by naming convention.

- A capability crate outside `modules.toml` is not automatically a platform
  module.
- A `runtime = "extension"` manifest entry is a deployment-scoped contribution
  composed through the canonical runtime-extension seam and is not a tenant
  lifecycle member.
- A normal `runtime = "module"` entry uses the `Core/Optional` tenant lifecycle
  classification.
- Moving a capability between these composition modes is an architectural
  boundary change and must update manifests, runtime registration, owner docs,
  verification, and ADRs when non-trivial.

## 11. Documentation Must Reflect Code

Use code and wiring for current behavior. Use accepted decisions for target
architecture. Document remaining gaps and verification without promoting
untested claims.

This especially applies to:

- Module taxonomy
- Event flow
- API surface
- Host wiring
- Tenant and RBAC boundaries

## 12. Boundary Changes Require Synchronous Updates

When changing architectural boundaries, the following must be updated simultaneously:

1. Local docs of the affected component
2. Central docs in `docs/`
3. `docs/index.md`
4. Verification docs if the verification contract changes
5. ADR if the change is non-trivial

## Related Documents

- [Platform Architecture Overview](./overview.md)
- [Module Architecture](./modules.md)
- [Platform Diagrams](./diagram.md)
- [Module Platform Overview](../modules/overview.md)
- [`rustok-module.toml` Contract](../modules/manifest.md)
- [Settings and Configuration Architecture](./settings.md)
