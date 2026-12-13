---
id: doc://docs/architecture/modules.md
kind: project_overview
language: markdown
last_verified_snapshot: snap_jsonl_00000021
source_language: markdown
status: verified
---
# Module Architecture

This document captures the architectural view of the RusToK modular platform:
what counts as a platform module, where the boundary lies between module crate,
support/capability crate and host application, and where the source of truth
for runtime and documentation contract lives.

## Base Model

For tenant-managed native modules, `Core` and `Optional` describe
lifecycle. A `runtime = "extension"` entry is deployment-scoped.
The selected `modules.toml` defines native composition. A third-party
artifact has its own identity, admission and lifecycle.

## Extension and delivery boundaries

Use [published operations](../backend/module-backend-architecture.md#publishing-a-contract)
for real cross-owner work. For a replaceable provider, declare what is
replaceable, version compatibility and who selects it. A package can
supply a provider without inheriting the owner's authority. Keep settings
and policy with their owners. Use the existing [control plane](../../crates/modules/rustok-modules/docs/README.md)
and [authoring profiles](../modules/module-authoring.md#select-an-extension-profile).

| Boundary | Evidence before use |
| --- | --- |
| Publication and trust | Verify publisher, immutable artifact digest, dependency closure and build inputs. Review native build scripts and code under the trusted build policy. [Verification workers](../../DECISIONS/2026-07-13-module-trust-verification-transport.md) provide evidence to Modules. |
| Release and placement | Install and select a compatible implementation. Verify the exact release and [observed deployment](../../DECISIONS/2026-11-27-artifact-deployment-readiness-authority.md). Report pending rollout or incompatibility. |
| Tenant and invocation | Check current enablement, feature settings, caller authority and [execution grant](../../DECISIONS/2026-11-27-artifact-execution-capability-lease.md). Revocation must prevent unauthorized new work. |
| Upgrade or removal | Validate [migration safety](../../DECISIONS/2026-11-05-migration-safety-assessment.md), fence stale executions, drain obligations and retain data. Check dependants before disabling a provider. |
| Transfer and recovery | Use [data ownership and snapshot identity](../../DECISIONS/2026-07-22-artifact-data-snapshot-restore.md) and [physical object identity](../../DECISIONS/2026-12-08-module-physical-object-identity.md). A matching slug, package version or installation ID alone cannot authorize reattachment. |

These are acceptance requirements. Check implementation progress per
owner and profile. A backup alone cannot establish safe restoration.

## Sources of Truth

### Runtime

- Composition root: `modules.toml`
- Runtime registration: `apps/server/src/modules/mod.rs`
- Manifest/runtime validation: `apps/server/src/modules/manifest/mod.rs`
- Base module contracts: `crates/libs/rustok-core/src/module.rs`
- Module artifact control plane: `crates/modules/rustok-modules`
- Neutral sandbox execution foundation: `crates/workers/rustok-sandbox`

### Documentation

- Root `README.md` of the component in English captures the public contract:
  `Purpose`, `Responsibilities`, `Entry points`, `Interactions`
- Local `docs/README.md` in English captures the live runtime/module/app contract
- Local `docs/implementation-plan.md` in English captures the live development plan
- Central docs in `docs/modules/*` provide the map and navigation, but do not replace
  local component docs

When changing ownership, runtime contract or module boundaries, first
update local component docs, then central docs.

## Component Types

### Platform Modules

A platform module:

- Is declared in `modules.toml`
- Has `rustok-module.toml` if it is `source = "path"`
- Passes scoped validation through `cargo xtask module validate <slug>`
- Participates in runtime/module lifecycle as `Core` or `Optional`

The current scope of platform modules can be found in:

- [Module Platform Overview](../modules/overview.md)
- [Module and Application Registry](../modules/registry.md)

### Shared / Support Crates

These crates provide foundation or shared contracts for platform modules and the host layer:

- `rustok-core`
- `rustok-api`
- `rustok-runtime`
- `rustok-sandbox`
- `rustok-web`
- `rustok-fba`
- `rustok-cli-core`
- `rustok-events`
- `rustok-storage`
- `rustok-test-utils`
- `rustok-commerce-foundation`

They may have their own `README.md` and local docs, but are not required to have a slug in
`modules.toml`.

### Capability Crates

Capability is an architectural role. Check the [current module map](../modules/overview.md#platform-modules)
for lifecycle classification. For example, the stock manifest selects
Alloy and Flex as optional modules, Iggy Connector as Core and AI through
deployment-scoped extension composition. The [preset plan](../modules/module-presets-plan.md)
tracks the intended AI transition.

### Host Applications

Host applications assemble the runtime and mount module surfaces:

- `apps/server` — composition root and main runtime host
- `apps/admin` — Leptos admin host
- `apps/storefront` — Leptos storefront host
- `apps/next-admin` — Next.js admin host
- `apps/next-frontend` — Next.js storefront host

A host application must not become the canonical owner of module-owned domain logic
or UI surfaces.

The same rule applies to transport types: a host can combine owner-provided
GraphQL roots through `MergedObject`, but concrete connection types, resolvers and DTOs
remain in the owner/support crate. Cross-module integration surface belongs to a separate
support crate, not to `apps/server`.

Backend module implementation must follow the backend module guides:

- [Backend Module Architecture](../backend/module-backend-architecture.md)
- [Backend Module Implementation Guide](../backend/module-backend-implementation.md)
- [Backend Module Verification Guide](../backend/module-backend-verification.md)

The key foundation split is stable: `rustok-api` owns API contracts,
`rustok-runtime` owns executable runtime helpers, `rustok-web` owns Axum boundary helpers,
`rustok-fba` owns FBA metadata, and `rustok-cli-core` owns CLI provider contracts.

Backend module file ownership follows the same split:

- `crates/modules/rustok-<module>/src` owns implementation, services, migrations and GraphQL/REST entrypoints.
- The nested `ports/` package publishes owner contracts and optional gRPC adapters.
- `crates/modules/rustok-<module>/contracts` owns published OpenAPI/GraphQL/FBA evidence artifacts;
- `crates/modules/rustok-<module>/docs` owns local implementation plan and readiness evidence;
- `crates/modules/rustok-<module>/cli` owns optional external command adapters and uses
  `rustok-cli-core`;
- `apps/server` mounts and composes owner-owned entrypoints, but must not become the owner
  of module services, DTOs, command providers or business policy.

## Canonical physical source layout

Native platform modules use the canonical responsibility-oriented source vocabulary
defined in the backend implementation guide and
[ADR 2026-09-18](../../DECISIONS/2026-09-18-canonical-native-module-source-layout.md).
The physical layout does not transfer semantic ownership: domain, services,
persistence, integrations and transports remain facets of one module owner.
Semantic eligibility as a reference is defined separately by the
[canonical native module reference contract](../../DECISIONS/2026-09-18-canonical-native-module-reference-contract.md).

`rustok-blog` is the first strict reference implementation. Existing modules are
migrated incrementally and are enrolled in
`npm run verify:module-source-layout` only after their bounded refactor is
complete. Shared/support libraries follow the same responsibility separation but
do not create module-only lifecycle or migration scaffolding when it is not part
of their contract.

## UI Composition Policy

If a module provides UI, that UI remains module-owned:

- Leptos surfaces are published through `admin/` and `storefront/` sub-crates
- Host applications only mount these surfaces through manifest-driven wiring
- Internal Leptos data layer is built on `#[server]` functions by default
- GraphQL remains a parallel transport contract and is not removed
- Locale comes from the host-provided contract, not from a package-local fallback chain

The mere presence of an `admin/` or `storefront/` folder is not considered proof of
integration. The canonical source of truth here is `rustok-module.toml`.

## Events and capability layers

[Events](./event-flow-contract.md) owns deployment-wide delivery selection.
`rustok-events` publishes typed event contracts. The current build still
includes Outbox and Iggy Connector. Only the admitted delivery path handles
new publications. A configured connector alone does not activate Iggy.

## Install/Uninstall and Tenant Lifecycle

Three levels must be distinguished:

### Platform-level Composition

Platform-level composition is defined through `modules.toml` and build/runtime
registration. This determines:

- Which modules are included in the build
- What dependency edges they have
- Which path-modules must have `rustok-module.toml`
- What scoped contract must pass `xtask`

The dependency graph is the minimal unconditional runtime kernel, not the union of
providers used by optional features or particular domain data. Tenant-selected
integrations and entity/operation-specific capabilities follow the
[Settings and Configuration Architecture](./settings.md). An enabled consumer alone
must not force a provider when a valid provider-free mode exists.

### Schema Composition

Schema composition in the current version is defined by the server `Migrator` in
`rustok-migrations`, which combines platform-core and module-owned
migrations into a single globally sorted list. Installer v1 must not
promise physical exclusion of optional module schema artifacts from the database just
because the module is disabled at the tenant level.

### Tenant-level Enable/Disable

Tenant lifecycle applies only to `Optional` modules and works on top of the already
assembled platform composition. It must not:

- Switch `Core` modules
- Turn capability crates into platform modules
- Break the dependency graph described in `modules.toml`
- Delete or hide already applied module-owned schema artifacts

Disable is not settings deletion. Static/native module settings and localized
values remain retained, while effective serving is denied by module policy.
Re-enable must validate the retained normalized document against the exact active
settings schema before any lifecycle hook. The complete current/target matrix is
defined by the [Settings and Configuration Architecture](./settings.md).

## Related Documents

- [Module Platform Overview](../modules/overview.md)
- [Module and Application Registry](../modules/registry.md)
- [Module Documentation Index](../modules/_index.md)
- [`rustok-module.toml` Contract](../modules/manifest.md)
- [Module Platform Crate Registry](../modules/crates-registry.md)
- [Backend Module Architecture](../backend/module-backend-architecture.md)
- [Backend Module Implementation Guide](../backend/module-backend-implementation.md)
- [Module Documentation Template](../templates/module_contract.md)
- [Settings and Configuration Architecture](./settings.md)
- [Platform and module settings ADR](../../DECISIONS/2026-09-22-platform-module-settings-architecture.md)

## Runtime Control Plane and Lifecycle

The active runtime composition of modules is stored in `platform_state`. On
first startup, RusToK validates the bootstrap manifest and checks it against
the compiled module registry before creating the active snapshot.
Composition changes are performed as atomic control-plane operations: the manifest is validated against the registry, `platform_state`
is updated via revision/CAS, and the build job receives `manifest_ref = platform_state:<revision>` in the same DB transaction.
The manifest hash is a SHA-256 of the canonical JSON of the full snapshot, including settings/build/source/dependency metadata.

Tenant enable/disable must go through `ModuleLifecycleService::toggle_module()` with an authenticated actor UUID, non-nil idempotency UUID, and reviewed static lifecycle revision: the operation journal
is written before changing tenant state, including an explicit no-op intent, compat `on_enable`/`on_disable` hooks are executed as pre-hooks, and the successful state
change and operation transition to `committed` are fixed in one commit. Static settings and recovery share the same tenant/module lifecycle aggregate, so their revision cannot race enablement. An exact idempotency retry returns that original operation. GraphQL and Leptos SSR/admin surfaces
do not own lifecycle taxonomy or journal metadata: the server GraphQL mapper publishes canonical error codes
(`BAD_USER_INPUT`, `IDEMPOTENCY_CONFLICT`, `MODULE_HOOK_FAILED`, `INTERNAL_ERROR`) and recovery/journal fields, while Leptos SSR/admin
layers only pass through the payload without local remap.

Module-owned migrations with cross-module foreign keys or order assumptions must declare ordering metadata next to their exporter through `migration_dependencies()` and pass it through `MigrationSource::migration_dependencies()`. The server migrator aggregates these descriptors through the module `MigrationSource` contract for all module crates whose migrations are included in the server migrator; modules without cross-module ordering metadata use default empty descriptors. The migrator then performs a topological sort and treats missing dependency/cycle as a runtime/test contract error. The current aggregated baseline covers explicit boundaries `channel -> auth`, `pricing/inventory -> product variants`, `commerce collections/categories -> product`, `blog/forum taxonomy joins -> taxonomy`.

### Current Control-plane/Module Lifecycle Contract

- Composition updates are performed only through server-owned orchestration: validation, `platform_state` CAS/revision update and build enqueue are in one transaction boundary; `manifest_ref` has the form `platform_state:<revision>`, and `manifest_hash` is computed through a shared SHA-256 canonical snapshot helper.
- Tenant module lifecycle has owner-owned toggle, settings, and recovery entrypoints with authenticated actor, idempotency, and expected-revision identities. They share `module_static_tenant_lifecycle`, whose inherited/default revision is zero and whose execution claim fails concurrent commands closed. Direct model-level writes and admin-side SQL/bypass are not contract surfaces.
- Lifecycle journal uses statuses `validated/running/committed/failed`; it binds a static toggle correlation to its idempotency UUID, commits an explicit no-op receipt, and post-hook failure does not roll back committed tenant state but creates a failed operation with recovery metadata (`status`, `issue`, `retryable`, `recommended_action`, `correlation_id`, `requested_by`, `error_message`).
- Recovery is performed only through canonical GraphQL/service surface: `moduleOperationRecoveryPlan`, `failedModuleOperationRecoveryPlans`, `retryFailedModuleOperationPostHook`, `compensateFailedModuleOperation`. The authenticated transport derives tenant and actor UUIDs and supplies a non-nil idempotency UUID plus expected aggregate revision to the typed owner recovery command; it never provides actor display text. Compensation is allowed only for `post_hook_failed` operations when the current effective state still matches the committed requested state.
- GraphQL mapper owns error taxonomy (`BAD_USER_INPUT`, `IDEMPOTENCY_CONFLICT`, `REVISION_CONFLICT`, `MODULE_HOOK_FAILED`, `INTERNAL_ERROR`); Leptos SSR/admin layers must pass through and must not remap taxonomy/journal/recovery fields. `updateModuleSettings` and reviewed `compareAndSwapModuleSettings` use the same revision/receipt contract and return the owner-issued next revision.
- Module migration ordering is fixed by descriptor contract: module crates export `migration_dependencies()` next to `migrations()` and return it through `MigrationSource::migration_dependencies()`, the server migrator aggregates descriptors through the module contract for all module crates whose migrations are included in the server migrator, performs topological sort, preserves deterministic lexical tie-breaker for independent migrations and fails on missing dependency/cycle.
