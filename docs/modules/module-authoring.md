---
id: doc://docs/modules/module-authoring.md
kind: project_overview
language: markdown
last_verified_snapshot: snap_jsonl_00000021
source_language: markdown
status: verified
---
# How to Write a Module in RusToK

This document is the canonical entry point for a developer or AI agent writing a new module or making a major module refactor. It does not duplicate architecture documents line by line, but fixes the practical contract: how to assemble the backend and UI of a module so as not to break platform boundaries.

If you need a short answer to the question "where to start", the order is:

1. Identify the owner, real consumer, required operation and extension profile.
2. Specify [the public contract](../backend/module-backend-architecture.md#publishing-a-contract)
   and expected behavior. Reuse an existing operation where possible.
3. Identify [what still works without each provider](../architecture/overview.md#optional-capabilities-by-operation).
   Bind the implementation, then compose any module-owned UI.
4. Exercise the supported paths and publish the evidence with the owner docs.

## Select an extension profile

Choose the narrowest profile that supports the operation. The table describes
the current integration surfaces. It is not a list of permissions granted to
a new package.

| Contribution | Trusted native build | WebAssembly guest | Independent provider |
| --- | --- | --- | --- |
| Commands and queries | Owner ports and explicit bindings through the host or `ModuleRuntimeExtensions` | Only admitted [WIT host calls](../../crates/utils/rustok-module-sdk/docs/README.md). No arbitrary owner calls. | Only operations in the authenticated, configured transport profile. |
| Permissions and settings | Use owner declarations, policy and existing settings schemas. | Modules validates artifact declarations. RBAC grants and scoped host handles are separate. | Authenticate the peer and validate delegated scope. A service cannot self-grant. |
| Events | Typed owner facts through the injected transactional writer and registered handlers. | Granted `platform.events` publication uses the existing guest envelope. No automatic handler or new typed family. | Explicit producer or consumer contract and delivery evidence. RPC support alone is insufficient. |
| Search and Index | Registered owner sources and admitted reads. Follow [Index integration](../../crates/modules/rustok-index/docs/module-source-integration.md). | No current `platform.index` or `platform.search` route. | Named read or replay operations only. No general remote source registry. |
| Data, objects, cache and jobs | Owner storage and migrations, approved cache operations and bound jobs where provided. | Granted data and object operations only for that scope. No ambient SQL, cache client or general job registration. | Provider-owned resources and declared operations. A worker needs separate lifecycle evidence. |
| UI and APIs | Selected packages and mounted owner transports. | Admitted artifact descriptors rendered by supported hosts. WIT cannot install Rust or React code. | Independently verify client routes and actions against the selected backend. |

For a trusted native module's own permissions, see
[the RBAC declaration and decision port](../../crates/modules/rustok-rbac/ports/README.md).
Declare names from the module registration hook and consume the host's native
decision handle during an authenticated request. Do not add an entry to the
platform permission enum or pass a caller-supplied tenant, user, or role.

For current guest routes see [host composition](../../apps/server/src/services/artifact_runtime.rs).
Rhai has its own executor and policy. Check those grants separately. Do not
infer guest support from a native trait, a successful build or a feature name.

**Example.** A supplier wants to add an offer's dispatch time to a catalog.
For an embedded supplier, publish just the typed offer field and allowed use,
then test one authorized operation. Ask who controls the offer, whether
dispatch time affects selection or display only, and whether the caller can
see it after withdrawal. A WASM guest cannot publish that Index schema today.
Record the missing capability with its owner before designing a host route.

For a new provider of an existing slot, document the selection rule,
cardinality, required versions, behavior on absence and revocation. Exercise
the same cases as a built-in provider. Record any handwritten platform
edits as gaps in the [external contract check](../backend/module-backend-verification.md#external-contract-evidence).

### Tenant scope in domain modules

[Tenant stays in core](../../DECISIONS/2026-12-26-core-tenant-isolation.md) in both
deployment modes. The same extension runs unchanged when the installation
starts serving multiple projects.
Write Blog in terms of posts and comments. Never require authors to supply
tenant IDs, add tenant columns or filters, select a Tenant port, implement
an extra workspace callback or check module grants. This applies equally
to built-in packages, marketplace extensions and generated templates.

The host admits the operation and binds its repositories, transactions,
settings, files, cache, queues and event publishing. Domain code may ask
for a language when it needs one. How that language was selected stays
outside the module.

For a native module with one UUID-keyed table, see the
[bound table contract](../../crates/libs/rustok-api/docs/README.md#bound-tables)
and [Forms service](../../crates/modules/rustok-forms/src/services/mod.rs).
Pass the bound table to the service for the current operation. Keep the
business model independent of physical partition columns. The original
migration remains authoritative for the physical schema.

When migrating existing native edits that must publish an event, pass a
[bound write](../../crates/libs/rustok-core/docs/README.md#bound-writes)
through the owner facade. Keep construction and any caller-owned transaction
in the trusted adapter. A related row can inherit isolation only when the
database enforces a direct foreign key to a globally unique root.

Existing explicit scope keys and predicates protect shared data until the host guarantees
equivalent isolation. Treat them as migration constraints. Do not copy
them into new extension contracts or remove them from shared tables early.

Verify profile changes and grant withdrawal through the host and the platform
owners, using an existing domain operation as the observable result. Keep
module-level cases for the module's own invariants, including isolation
of its data. Reuse the platform scenario across modules.

Keep direct Tenant dependencies out of all Cargo targets, including tests.
For integration fixtures that need platform state, add
[`rustok-test-host`](../../crates/utils/rustok-test-host/README.md) only to
`[dev-dependencies]`. The `module-settings` feature supplies the Modules
readers for fixtures that need stored settings. Keep owner-specific
tables and grant rules out of the consumer fixture.

## Before Starting

Before any module changes, be sure to check:

- [Module Platform Overview](./overview.md)
- [Module Architecture](../architecture/modules.md)
- [`modules.toml` and `rustok-module.toml` Contract](./manifest.md)
- [Platform Database Schema](../architecture/database.md)
- [i18n Architecture](../architecture/i18n.md)
- [API Architecture](../architecture/api.md)
- [Backend Module Architecture](../backend/module-backend-architecture.md)
- [Backend Module Implementation Guide](../backend/module-backend-implementation.md)
- [Backend Module Verification Guide](../backend/module-backend-verification.md)
- [`apps/server` Documentation](../../apps/server/docs/README.md)
- [`apps/admin` Documentation](../../apps/admin/docs/README.md)
- [Workspace CLI `xtask`](../../xtask/README.md)
- [Implementation Plans Registry](./implementation-plans-registry.md)

## What Counts as a Module

In RusToK, a module is not "any crate in `crates/`". A canonical platform module:

- is declared in `modules.toml`;
- has a `slug`, ownership and runtime contract;
- passes scoped validation via `cargo xtask module validate <slug>`;
- publishes backend and, if necessary, module-owned UI surfaces through the manifest.

A support/crate/capability layer can live alongside a module, but that does not automatically make it a tenant-toggled module. This is especially important for `rustok-core`, `rustok-api`, `rustok-storage`, `rustok-mcp`, `rustok-ai`, `alloy`, `flex` and similar foundation layers.

If a support/capability crate publishes a runtime seam, the canonical connection method is now one:

- module-owned backend crate registers capability via `RusToKModule::register_runtime_extensions(...)`;
- host builds a single `ModuleRuntimeExtensions` and passes it to all shared entrypoints;
- consumer entrypoints that depend on such a capability must fail explicitly when the shared registry is absent, rather than silently falling back to hardcoded built-ins; the error message must be actionable (which capability was not found, which consumer entrypoint is affected, which module/owner is expected and how to fix the configuration). Graceful degradation is only allowed as an explicitly documented opt-in mode (e.g. feature-disabled/read-only), with a warning in logs/metrics and without implicit substitution of built-ins;
- if a capability is introspected by shared operator/admin surfaces, the provider must publish owner-aware metadata instead of forcing the host to map slugs to labels rigidly;
- a capability crate does not automatically get its own slug in `modules.toml` as a result.

For SEO-capable modules, an additional rule applies:

- mount SEO authoring in the entity editor under the [optional integration UI contract](../UI/module-package-architecture.md#optional-integrations-inside-module-editors);
- provider in `rustok-seo-targets` only returns typed target records and a safe `template_fields` map (`title`, `description`, `route`, `locale`, slug/handle/id fields);
- templates for `title`, `meta_description`, canonical, robots, Open Graph and Twitter are rendered only by `rustok-seo`;
- the owner module must not introduce its own SEO-template runtime or pass raw HTML/JSON into the template context.

If a target participates in bulk SEO, the provider must provide stable summaries and fields sufficient for safe remediation: `preview_only`, `apply_missing_only`, `overwrite_generated_only` and `force_overwrite_explicit` are executed in `rustok-seo`, not in the owner module.

## FFA/FBA-First Gate for New Modules

A new module or major module split must not start with a host-owned UI, ad-hoc transport
handler or direct addition of tables to an umbrella module. Before the first transport/UI PR,
an FFA/FBA gate is mandatory:

1. Fix the `slug`, ownership, runtime role and local `docs/implementation-plan.md` with an
   FFA/FBA status block.
2. Describe the canonical domain/application service contract before REST, GraphQL, `#[server]` or
   host wiring.
3. Identify which request-context fields the operation needs at each boundary and how
   domain errors map to transport errors. Follow the [tenant scope rule](#tenant-scope-in-domain-modules).
4. Describe data ownership, consistency model, migrations and i18n storage contract.
5. Express cross-module dependencies through explicit ports/events/provider seams, not through
   access to other repositories' internals or host-specific globals.
6. Add a row to the central FFA/FBA readiness board before module-owned UI appears, and if
   there is no UI, leave the surface as `no module-owned UI` / `no_ui_boundary` with FBA status.
7. Only after this add transport adapters (`#[server]`, GraphQL, REST/RPC) and
   module-owned UI as a thin adapter through the module-owned `transport/` facade.

If an already completed functional slice does not pass this gate, the next change set first
brings it to FBA-ready boundary evidence and only then extends functionality.

### Reference modules

Blog and Product illustrate the same native module contract. Follow Blog for
responsibility-based backend placement and Product's mounted catalog surfaces
for framework-independent UI policy, transport selection and host composition.
The [backend guide](../backend/module-backend-implementation.md) and
[UI package guide](../UI/module-package-implementation.md) define the rules
for both examples. Each live Next.js surface registers its owner package and
route alongside its Leptos counterpart in the module manifest.

Run `cargo xtask module lint <slug>` for the common source and package checks.
Use the module's implementation plan for the applicable runtime and parity
evidence. Copy only the responsibilities and capabilities that the new owner
actually implements.

## Release and Data Rollback Readiness Gate

Every platform module (Core, Optional, or Capability extension) must declare its release, rollback, and data boundary readiness.
A stateless module or one without persistent tables must record an explicit `data boundary: none`.
This removes ambiguity between "reviewed and not applicable" and "not reviewed."

The readiness label `Runtime kind` is a release/rollback reporting field, not a
third `RusToKModule::kind()` taxonomy. `Core` and `Optional` describe
tenant-lifecycle module entries; `Extension` means the manifest entry uses
`runtime = "extension"` and is composed through the deployment-scoped extension
seam rather than the tenant-toggled `ModuleRegistry`.

Before any module PR is merged:
1. Provide the canonical `## Release and Data Rollback Readiness` block in `docs/implementation-plan.md` specifying:
   - `Runtime kind`: Core | Optional | Extension
   - `Rollback unit`: Component | Family | Platform
   - `Data boundary owner`: Persistent table names, CAS blob namespace, or explicit `data boundary: none`
   - `Native migrations`: Declared migrations with safety metadata or `none`
   - `Supported migration policy`: `AdditiveOnly` | `ExpandContract` | `MaintenanceOnly` | `none`
   - `Predecessor standby strategy`: `Standby DB + Slot` | `Hot-Standby Slot` | `CAS Hold Blob` | `none`
   - `Rollback eligibility`: `AutomaticSingleAttempt` | `DeniedMaintenanceOnly`
   - `Recovery invariants`: Monotonic epoch, idempotency receipts, zero-flapping
2. Add a synchronized row to the compact central readiness board in [`docs/modules/registry.md`](./registry.md#module-release-rollback-and-transition-readiness-board).
3. If the module declares native migrations, extend them with exact safety metadata via `MigrationSource::migration_safety_metadata`.

### Structural Minimum for an FBA Increment

For FBA translation, the same standard applies as in the unified plan
`docs/research/fluid-backend-architecture-unified-plan.md`: local status block, central board,
runtime metadata/registry, owner-owned contracts, anti-drift/fallback verification and evidence
packet. All native owners target embedded and independent execution. Use the
[canonical FBA layout](../backend/module-backend-implementation.md#remote-fba-module-layout)
for new modules and conversions. The native scaffold starts with owner identity,
records the published `ports/` and standalone composition slots, and uses the same
packaging lint as a conversion. Check the [generator coverage](../../xtask/docs/implementation-plan.md#public-contract-migration)
before copying a generated dependency. When a provider contract changes,
exercise its generated consumers in the [FBA migration](../research/fluid-backend-architecture-unified-plan.md#native-scaffolding-and-public-contracts).
The working name FBA is not carried over into type names without necessity: code-facing
contracts use neutral `*Port`, `PortContext`, `PortError`, `provider` and `consumer`.

### Declare the FBA profile scope

For each provider/consumer track, name its operations, required capabilities, selected
topology, storage/transaction placement and evidence. Distinguish an embedded boundary,
a remote capability profile and a whole-module remote deployment. Required command,
query, event, background, migration/lifecycle and UI paths must all be covered before
the last claim is made. Missing optional capabilities fail explicitly; they must not be
described as implemented merely because the trait has a default method.

Publish real cross-owner contracts and optional gRPC adapters in `<owner-package>-ports`.
Put implementation, owner data and the opt-in standalone binary in the owner package.
Keep native SQL transaction participants in the local implementation until their
business operation has an explicit cross-process consistency contract.
The composition root selects and constructs providers. See the
[canonical FBA contract](../backend/module-backend-architecture.md#fba-contracts).

### New Implementation Without Legacy Layer

RusToK is at the stage of initial implementation. FFA/FBA refactoring here is not
a migration of an old production system and should not preserve the former internal architecture.

Mandatory rules:

1. Immediately implement the target contract and target module structure.
2. In one change set, migrate all internal call sites to the new port, adapter or entry point.
3. After migration, delete replaced ports, facades, adapters, aliases, feature flags and wiring.
4. Do not add compatibility wrappers, dual old/new paths, fallback to legacy implementation,
   deprecated aliases or temporary old ports "just in case".
5. Do not keep the old signature just for internal callers: callers must be
   rewritten to the target contract.
6. A temporary bridge is only allowed by direct requirement for staged external migration.
   It requires a removal owner and a specific removal deadline in the module plan.

Mandatory current platform contracts are not considered legacy compatibility. For example,
GraphQL remains a parallel contract according to platform rules, but must not serve as a
fallback to an outdated internal port or duplicate old business logic.

## Backend

The detailed backend contract lives in the backend module guides:

- [Backend Module Architecture](../backend/module-backend-architecture.md)
- [Backend Module Implementation Guide](../backend/module-backend-implementation.md)
- [Backend Module Verification Guide](../backend/module-backend-verification.md)

These guides are mandatory for module services, ports, GraphQL/REST handlers,
Leptos `#[server]` adapters, FBA metadata and CLI adapters. The rest of this section
is a summary and must not be used to bypass the detailed backend guides.

### 1. First Fix the Runtime Contract

Minimum for a backend module:

- entry in `modules.toml`;
- `rustok-module.toml` with correct `module.slug`, `module.version`, `module.description`, `module.ui_classification`;
- root `README.md` in English;
- local `docs/README.md` and `docs/implementation-plan.md` in English. Follow the [module documentation policy](../../AGENTS.md#module-developer-documentation) and [Blog developer guide](../../crates/modules/rustok-blog/docs/README.md) when organizing the public API, task guides and verification.
- for a new module/support crate, be sure to add a row to the [implementation plans registry](./implementation-plans-registry.md) (`Global board`) according to the registry format: minimum `Plan ID`, `Module/Crate`, `Plan doc` and `Status`.

Canon:

- composition and module taxonomy: [overview.md](./overview.md)
- manifest contract: [manifest.md](./manifest.md)
- ownership map: [registry.md](./registry.md)

### 2. Do Not Invent Your Own Backend Contract

The module backend must fit into the general platform flow:

- transport ownership goes through `apps/server`, but the business/domain contract remains with the module;
- Leptos `#[server]` — default internal data layer for Leptos surfaces, but GraphQL remains in parallel;
- REST is only needed where an explicit HTTP contract is really needed: integrations, webhooks, ops, module-owned routes;
- you cannot make package-local auth, locale, tenant or RBAC shortcuts.
- runtime registries and provider seams must be registered through the common `ModuleRuntimeExtensions`,
  not through host-specific globals or ad-hoc singleton wiring.

Canon:

- API surfaces: [api.md](../architecture/api.md)
- routing and transport boundaries: [routing.md](../architecture/routing.md)
- server host contract: [apps/server/docs/README.md](../../apps/server/docs/README.md)
- backend implementation guide: [module-backend-implementation.md](../backend/module-backend-implementation.md)

Foundation ownership is fixed:

- shared port primitives stay in `rustok-api` and domain operations in owner contracts;
- executable runtime helpers go to `rustok-runtime`;
- Axum response/error/extractor helpers go to `rustok-web`;
- FBA provider/consumer metadata goes to `rustok-fba`;
- CLI command/provider contracts, including typed command execution, go to
  `rustok-cli-core`.

Do not expand `rustok-api` or `apps/server` just because a backend helper is needed.

The module backend layout is fixed as well:

- domain/application code goes in `crates/modules/rustok-<module>/src`;
- published native owner ports and optional gRPC adapters go in the nested `ports/` package;
- public contract and FBA evidence artifacts go in module-local `contracts/`;
- local roadmap and FFA/FBA evidence go in module-local `docs/`;
- operational command adapters go in module-local `cli/` and depend on
  `rustok-cli-core`;
- `admin/` and `storefront/` remain optional module-owned UI adapter packages;
- `apps/server` only mounts routes, assembles runtime state and composes owner-owned
  entrypoints.

The module's public API owns the operation. Its `cli/` adapter binds the
operation to the platform runner. The [CLI registry](../backend/module-backend-implementation.md#cli-adapters)
composes the selected module adapters.

### 2.1 Follow the Canonical Native Source Layout

For a new native module or a major source refactor, follow
[`module-backend-implementation.md`](../backend/module-backend-implementation.md)
exactly. `rustok-blog` is the first strict reference implementation. Do not
copy the historical flat shape of another module and do not treat the standalone
WASI `rustok-module-template` as a native server-module template.

Unused slots are omitted. When a responsibility grows, split it below its
canonical owner directory rather than inventing a new top-level convention.
Use the same [file placement rules](../backend/module-backend-implementation.md#file-placement-for-reference-capabilities)
for new capabilities and incremental moves in existing modules.
Run `cargo xtask module lint <slug>` to check the shared source, FFA and CLI
contracts and live Next.js package and route wiring. Embedded native providers use
`cargo xtask module lint <slug> --embedded`.
`npm run verify:module-source-layout` runs the reference checks on Blog and Tax
alongside the shared validator fixtures.

#### Reference modules

Use [Blog](../../crates/modules/rustok-blog/README.md) for the full native
source layout, UI and CLI. Use [Tax](../../crates/modules/rustok-tax/README.md)
for a compact embedded provider. Use the
[Product admin catalog](../../crates/modules/rustok-product/admin/README.md)
for mounted FFA pagination, route state and its transport boundary. Both use
the same native and FFA rules. The
[Product reference plan](../../crates/modules/rustok-product/docs/reference-hardening-current.md)
tracks the remaining source and execution gates.

### 3. Data and Migrations Follow the Common Storage Contract

You cannot invent your own storage schema for text, locale and identity.

Basic rules:

- language-agnostic state lives in base tables;
- short localizable fields live in `*_translations`;
- heavy localizable content lives in `*_bodies` if necessary;
- `locale` is stored normalized;
- audit payload and technical metadata must not turn into business copies;
- keep migration source in its existing owner package; when the shared installer needs schema without a domain runtime, select the owner's `migrations` feature without its `server` feature. A schema feature is not an installable module or a new owner. Preserve genuine shared dependencies and migration history; do not introduce a separate migration package merely to change a Cargo graph;
- module-owned migrations are exported through a local `migrations()` and the `MigrationSource` trait; if a migration creates FK or other strict ordering against another module crate's tables, there must be a `migration_dependencies()` with `MigrationDependencyDescriptor`, and the module `MigrationSource::migration_dependencies()` must return this exporter; `rustok-migrations` aggregates descriptors through `MigrationSource` for all module crates whose migrations are included in the platform migrator;
- a descriptor must only reference real migration names and pass server migrator tests for missing dependency, duplicate descriptor and cycle.

For a module managed by the native Install/Uninstall build selector, check
reverse Cargo dependencies as well as direct host features. Forum is the
reference: select the runtime, both Leptos UIs, and optional runtime consumers
through the same server feature; register only the module-owned schema source
in the shared installer inventory. Keep applied migration names, ordering, and
safety metadata stable, and do not infer data deletion from package removal.
Verify the absent and restored graphs with the
[Forum package-selection gate](../../scripts/verify/verify-leptos-forum-package-selection.sh)
and confirm that shared dependencies selected elsewhere remain linked.

Canon:

- DB contract: [database.md](../architecture/database.md)
- i18n contract: [i18n.md](../architecture/i18n.md)

### 4. Do Not Put Platform Rules in Strings and Ad-hoc JSON

For a backend module it is forbidden:

- to authorize actions by untrusted strings or header-based actor model;
- to build live authority from display labels;
- to keep the canonical read contract in arbitrary `details` JSON when a typed schema already exists;
- to mix public contract and internal audit storage.
- to hide module-owned runtime capability registration inside the host app such that a new provider
  requires manual editing of a central feature module instead of `register_runtime_extensions(...)`.

If an actor/principal/read-model is needed, use a typed contract, not string heuristics.

### 5. Backend Verification

Minimum checklist before completing work:

1. `cargo xtask module lint <slug>`
2. `cargo xtask module validate <slug>`
3. `cargo check -p rustok-server --lib`
4. targeted `cargo test` for the module and affected host/runtime
4. updated local module docs
5. updated central docs if architecture/runtime contract changed
6. module plan added/synchronized in `docs/modules/implementation-plans-registry.md`

## UI

### 1. UI in RusToK is Module-Owned, Not Host-Owned by Default

If a module publishes UI, that UI must live next to the module:

- Leptos admin/storefront — through `admin/` and `storefront/` sub-crates;
- Next.js surfaces — through corresponding host packages, but the ownership UI contract still remains with the module;
- the host only mounts these surfaces and provides route/auth/locale/runtime context.

Canon:

- module composition: [modules.md](../architecture/modules.md)
- UI package map: [UI_PACKAGES_INDEX.md](./UI_PACKAGES_INDEX.md)
- quickstart for UI packages: [UI_PACKAGES_QUICKSTART.md](./UI_PACKAGES_QUICKSTART.md)

### 2. For Leptos UI, `#[server]` First, Then Everything Else

For module-owned Leptos UI, the mandatory rule applies:

- the internal data layer is built by default through native `#[server]` functions;
- GraphQL remains a parallel transport contract and is not removed;
- you cannot replace existing GraphQL just because a `#[server]` path has appeared.

Canon:

- UI/GraphQL/server-functions: [graphql-architecture.md](../UI/graphql-architecture.md)
- admin host contract: [apps/admin/docs/README.md](../../apps/admin/docs/README.md)

### 3. UI Does Not Choose Locale Itself

A module-owned UI package does not have the right to invent its own locale chain.

Rule:

- effective locale comes from the host/runtime;
- Leptos packages read host-provided `UiRouteContext.locale`;
- Next packages use host/runtime locale providers;
- query/header/cookie fallback chain at the package level is forbidden.

Canon:

- i18n contract: [i18n.md](../architecture/i18n.md)
- UI host contract: [apps/admin/docs/README.md](../../apps/admin/docs/README.md)

### 4. UI Wiring Goes Through Manifest, Not Through "Magical Crate Presence"

The mere existence of an `admin/` or `storefront/` directory does not mean the surface is integrated correctly. The canonical source of truth here is the manifest.

You need to:

- declare the UI surface in `rustok-module.toml`;
- keep `module.ui_classification` in line with actual wiring;
- not leave orphaned host dependencies or feature entries after refactoring.

An optional module's server feature includes `mod-<dependency>` only for an
optional dependency that has its own server feature. Required, always-linked
modules remain in `depends_on` but do not get an invented `mod-*` feature.

Canon:

- manifest/UI wiring: [manifest.md](./manifest.md)
- module registry/index: [registry.md](./registry.md), [_index.md](./_index.md)

### 5. Migration Dependencies and Descriptor Evidence

If module migrations have cross-module FK/order assumptions, the module must
declare these dependencies alongside its migrations through `migration_dependencies()`
in the module migration source implementation. This does not replace `depends_on` from `modules.toml`:

- `depends_on` describes the runtime/module graph;
- `migration_dependencies()` describes ordering constraints between specific migrations.

Rules for new migrations:

1. If a migration references a table, index, enum/type or seed state of another module,
   add a descriptor dependency on the specific upstream migration.
2. The descriptor must reference only a real existing migration name/id.
3. The server migrator must aggregate descriptors through module `MigrationSource`, not
   through a package-local allowlist of a single crate.
4. Duplicate, missing descriptor and cycle failures are considered a migration contract error, not
   a flaky test.
5. For PostgreSQL smoke, use apply-from-zero and, for critical changes,
   incremental mode.

Set `RUSTOK_MIGRATION_SMOKE_ADMIN_URL` to an isolated PostgreSQL instance before running the migration checks.

```bash
./scripts/verify/verify-migration-smoke.sh
RUSTOK_MIGRATION_SMOKE_INCREMENTAL=1 ./scripts/verify/verify-migration-smoke.sh
```

For failure diagnostics, see [runtime guardrails runbook](../guides/runtime-guardrails.md#runtime-diagnostics-runbook).

### 6. UI Verification

Minimum checklist:

1. `cargo xtask module lint <slug>`
2. `cargo xtask module validate <slug>`
3. targeted `cargo check` for the UI crate and host app
4. `npm run verify:i18n:ui`, if locale bundles or locale wiring are affected
4. UI package docs and host docs updated if surface contract changed

### 7. Mandatory FFA/FBA Status Block for Modules with UI

For each module-owned UI package (admin/storefront/host-integrated surface) in the local
`docs/implementation-plan.md`, a status block is mandatory:

```md
## FFA/FBA status

- FFA status: `not_started | in_progress | phase_b_ready | parity_verified`
- FBA status: `not_started | in_progress | boundary_ready | transport_verified`
- Evidence:
  - UI/core/transport decomposition status
  - native `#[server]` + GraphQL parity status
  - backend boundary status (in-process/remote-ready), if applicable
- Last verified at (UTC):
- Owner:
```

Rules:

1. If the UI contract, transport wiring or module boundary is modified, the status block is updated in the same PR.
2. If a local block status changes, the central entry in `docs/modules/registry.md` (FFA/FBA readiness board section) is synchronously updated.
3. You cannot set `parity_verified`/`transport_verified` without explicit verification evidence in the PR and in the local plan.

### 8. Rule for Modules Whose UI is Planned but Not Yet Implemented

To avoid losing control over future UI surfaces, for modules with planned UI, a
mandatory preliminary rule applies:

1. If the UI is not yet implemented, the local `docs/implementation-plan.md` must still
   have an `## FFA/FBA status` block with `not_started` statuses and an explicit note in `Evidence`
   that the UI surface is planned but not published.
2. In the central `docs/modules/registry.md` (FFA/FBA readiness board), such a module must
   have a row with `not_started` status and a correct `Source plan`.
3. In the PR where module-owned UI (admin/storefront/host-integrated) first appears,
   the implementer must in the same change:
   - update the local status to at least `in_progress`;
   - synchronize the corresponding row in the central board;
   - attach initial verification evidence (minimum validate/check + transport parity note).

### 9. Periodic Release Verification Handoff

When a module is visited by the cyclic pre-release sweep in
[`docs/verification/PLATFORM_VERIFICATION_PLAN.md`](../verification/PLATFORM_VERIFICATION_PLAN.md),
update one current handoff block in the module's existing
`docs/implementation-plan.md`:

```md
## Periodic release verification handoff

- Cycle: `cycle-NNN`
- Status: `pending | in_progress | completed | blocked`
- Last verified at (UTC):
- Scope inspected:
- Findings: `P0=0, P1=0, P2=0, P3=0`
- Fixed in this pass:
- Remaining risks or blockers:
- Evidence:
- Next action:
- Resume command:
```

The master plan owns the current cursor and resettable queue. The local block owns the
component-specific handoff and is replaced on the next visit rather than accumulated
as a historical log. Completion counts only when the local cycle identifier matches
the current master cycle. Unfixed work must also be reflected in the module plan's
current priorities; a chat message or terminal transcript is not durable state.

## What is Forbidden

When writing a module, you cannot:

- consider any crate a module without `modules.toml`;
- invent a package-local i18n contract;
- transfer module-owned domain/UI ownership to the host app without an explicit reason;
- make runtime authority from string actors, display labels or untrusted headers;
- store localizable business text directly in base rows if the module already follows a multilingual contract;
- replace a typed public contract with raw `details` JSON;
- keep old internal ports, adapters, facades, aliases or execution paths after
  introducing the target contract;
- add a compatibility/fallback-to-legacy layer without a direct requirement, removal owner
  and removal deadline in the module plan;
- update only code without local/central docs if the contract has changed.

## Quick Decision Template

If an agent or developer needs to make a quick decision, use this order:

1. Is this a platform module or support/capability crate? (see [overview.md](./overview.md), [modules architecture](../architecture/modules.md))
2. What is its backend contract: GraphQL, REST, `#[server]`, events, migrations? (see [manifest contract](./manifest.md))
3. What data is language-agnostic and what is localized? (see [database schema](../architecture/database.md))
4. Does every valid consumer mode require each declared dependency? If not, model a tenant integration or contextual capability requirement instead of a static edge. (see [settings architecture](../architecture/settings.md))
5. If the module declares settings, who consumes each key and what happens on disable, re-enable, update, rollback, localization, secret rotation, and runtime activation? (see [settings architecture](../architecture/settings.md))
6. Does the module have a module-owned UI surface? (see [overview.md](./overview.md))
7. How does the host provide it with auth, locale, routing and tenant context? (see [modules architecture](../architecture/modules.md))
8. Which docs and verification gates must change together with the code? (see [PR / Review Checklist](#pr--review-checklist))

## PR / Review Checklist

This checklist is needed for any new module, major module refactor or module contract change. It can be run before a PR or during review.

### Backend checklist

1. The module is actually declared in `modules.toml`, not just exists as a crate.
2. `rustok-module.toml` is synchronized with the actual runtime contract.
3. `module.slug`, `module.version`, `module.description` and `module.ui_classification` do not diverge from code and wiring.
4. The backend does not invent its own auth, tenant, locale or RBAC contract.
5. Leptos `#[server]` is added as an internal data layer where needed, but GraphQL is not removed or secretly replaced.
6. REST is added only where an explicit HTTP contract is truly needed.
7. Language-agnostic state is stored in base tables, localizable fields are placed in `*_translations` or `*_bodies`.
8. Typed public contract is not replaced by string heuristics, `details` JSON or header-based authority.
9. Migrations, read-model and transport are updated consistently, without a half-migrated contract.
10. Old internal ports, adapters, facades, aliases and call sites are removed; dual old/new path is absent.
11. `cargo xtask module validate <slug>` and targeted `cargo check` / `cargo test` pass.
12. Every declared setting has a runtime consumer, canonical owner, typed scope,
    schema/update lifecycle, activation mode, localization classification, and
    secret policy; consumer modules do not read another owner's settings rows.
13. Every static dependency is required by every valid consumer mode; tenant-selected
    and entity/operation-specific capabilities remain outside the static graph.

### UI checklist

1. UI surface remains module-owned, not spread into the host app without an explicit reason.
2. UI wiring is described in the manifest, not based on "magical" crate or route presence.
3. `module.ui_classification` matches actual admin/storefront surfaces.
4. Leptos UI uses the native `#[server]` path as the default internal data layer.
5. GraphQL transport remains in parallel if the module already publishes a GraphQL surface.
6. The UI package does not invent its own locale selection and consumes the host-provided effective locale.
7. The host gives the module only context and mounting, not ownership of the domain UI contract.
8. No orphaned host dependencies, feature flags or outdated wiring after refactoring.
9. Local UI package docs and host docs are updated if the surface contract changed.
10. Targeted UI checks and `verify:i18n:ui` pass if locale bundles or locale wiring are affected.

### Docs checklist

1. Component root `README.md` updated.
2. Local `docs/README.md` updated.
3. Local `docs/implementation-plan.md` updated if the roadmap or target state changed.
4. `docs/index.md` updated if the documentation map changed.
5. No duplicate new document if a suitable one already existed.

## Scripts placement policy

- Module-specific scripts must live near the module in `crates/modules/<module>/scripts/` (or `apps/<app>/scripts/` for app-owned scripts).
- Repository-level `scripts/` is reserved for cross-platform orchestration and multi-module runners.
- If a script affects module runtime/public contracts, update both local module docs and central `docs/` references in the same change.
