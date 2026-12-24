# Backend Module Implementation Guide

Read this document when writing or modifying backend code for a platform module or backend
support crate.

For rationale, see [Backend Module Architecture](./module-backend-architecture.md). For
verification, see [Backend Module Verification](./module-backend-verification.md).

## Required Starting Point

Before changing backend code:

1. Read `docs/index.md`.
2. Read `docs/modules/module-authoring.md`.
3. Read this guide and the module's local `README.md` / `docs/implementation-plan.md`.
4. Check `docs/modules/registry.md` and `docs/modules/implementation-plans-registry.md`.
5. If naming changes are involved, follow the naming contract in `docs/standards/coding.md`.

## FBA implementation boundary

Use the [FBA architecture contract](./module-backend-architecture.md#fba-contracts)
before changing a module boundary. Inventory actual operations, dependencies and
ownership. Select providers in the host and test the mounted consumer paths.
Keep protocol framing in the adapter and use cases in the owner implementation.

### Remote FBA module layout

The [canonical FBA owner ports ADR](../../DECISIONS/2026-11-11-canonical-fba-owner-ports.md)
applies to all native domain and capability owners. A new scaffold and an existing
conversion use the same responsibility slots.

```text
crates/modules/rustok-<owner>/
  Cargo.toml                     # owner implementation
  rustok-module.toml             # one module identity
  src/
    lib.rs
    module.rs                    # embedded registration
    services/                    # owner use cases
    entities/                    # private persistence
    migrations/                  # owner data lifecycle
    bin/service.rs               # standalone composition, when implemented
  ports/
    Cargo.toml                   # <owner-package>-ports
    src/lib.rs                   # published owner ports and DTOs
    src/grpc/                    # client and server adapters for real RPCs
    proto/                       # published wire schema for those operations
    build.rs                     # feature-gated protocol code generation
```

Derive the ports package name from the root package name, for example
`rustok-product-ports` or `flex-ports`. Explicitly register `ports/` in Cargo
`workspace.members`. The ports package has no separate `modules.toml` entry.
The owner depends on the ports package in every implementation profile.
An explicitly separate schema-only `migrations` profile may omit that package;
the default and declared runtime, server, attached and service profiles must
activate it with a strong feature edge. Use published owner ports and events for
cross-module calls and keep outgoing requirements and native transaction seams
in the owner implementation. Keep owner runtimes, ORM types and storage drivers
out of the ports package and verify the resolved client-only dependency graph.

The historical Flex generation-table prerequisite is a narrowly documented
schema dependency, not a serving FBA operation. The
[MP-05 Flex consolidation correction](../modules/module-presets-plan.md#mp-05-flex-owner-consolidation-correction-2026-12-08)
keeps the shared DDL and numbered migrations in the single Flex owner. Auth,
Product and Commerce may retain the canonical `flex` dependency with default
features disabled and only `migrations` enabled, exclusively for their named
historical cache-generation migrations. Layout lint checks the manifest feature
closure and Rust source references; a serving use, feature escalation, another
owner or a source outside the audited DDL boundary remains a foreign-runtime
blocker. Forum still enables actual attached operations in its server profile.
Keep these schema-only declarations visible in the Cargo inventory; they are
not public contracts and do not certify independent schema installation. Do not
create a separate Flex migration owner, widen this historical allowance, or add
storage to portable ports to make lint green.

Expose `grpc-client` and `grpc-server` as additive opt-in features when publishing
request/response operations over gRPC. Gate protocol code generation and its build
dependencies. An event-only owner uses its event contracts and delivery adapter.
Declare the standalone binary explicitly in the owner manifest with
`path = "src/bin/service.rs"`, `required-features = ["service"]` and
`package.autobins = false`. Keep `service` out of default features. For a gRPC owner,
`service` enables `grpc-server` in its ports package. A conversion can preserve the
published executable name.

The native scaffold starts with owner identity and records these same slots in
its plan. Add the ports package when a real contract is published and add network
and service source when those profiles are implemented. Use
`cargo xtask module lint <slug> --fba` to require the published-contract package and
verify its layout and dependency boundary, including present gRPC and service source.
Layout lint is independent of execution evidence. Verify the actual owner library,
contract-only and gRPC client profiles, and standalone binary before promoting
the supported profile.

## Scaffold profiles and generation contract

This section defines the contract for `cargo xtask module new` and
`cargo xtask scaffold`. A non-dry-run native scaffold now runs
`cargo xtask module lint <slug>` followed by
`cargo xtask module validate <slug>` after registration unless
`--skip-validate` is explicitly supplied. With `--fba-resource` the
[validated apply path](../../xtask/src/scaffold/mod.rs) also runs the
FBA layout lint. Compilation and execution require separate evidence.

| Profile | Canonical owner | Required baseline | Must not inherit |
|---|---|---|---|
| Native module | `modules.toml`, module-local `rustok-module.toml` and `RusToKModule` | Cargo manifest, thin `src/lib.rs`, `src/module.rs`, owner README, local docs and contract tests | unimplemented domain/persistence/ports/UI merely to fill directories |
| Support crate | actual consumer/owner, without module lifecycle by default | Cargo manifest, narrow public API and owner docs | module manifest, native registration, synthetic migrations |
| Standalone WASI | `rustok-module-template` Component Model workflow | guest/WIT contracts and its separate packaging | native `module.rs`, native host wiring or SeaORM setup |

The native scaffold command accepts optional `--profile native` and rejects
`--profile support` and `--profile wasi`. The other profiles are **not**
supported modes of the native renderer; the WASI template remains separate.

The CLI rejects the retired `--connector` option. For an optional pair
use [Distribution bindings](../../DECISIONS/2026-12-08-module-presets.md#automatic-native-connectors)
and verify tenant policy and grants at invocation. An external protocol
with its own lifecycle can have an owner of its own.

The [record renderer](../../xtask/src/scaffold/fba.rs) keeps private
`--local-records` operations in the owner. For a real embedded consumer,
combine `--local-records --fba-resource <Variant> --fba-embedded` to
publish the nested `ports/` package and generate the embedded adapter.
The host supplies the owner binding; the consumer depends only on the port.
The embedded profile emits no gRPC, protobuf build or service target.
`--fba-resource` without `--fba-embedded` retains the feature-gated
service and optional gRPC adapters using the same port.
Use the [owner layout](#remote-fba-module-layout) for package boundaries.

For an actual native custom-field entity, opt in explicitly with
--with-db --entity <name> --local-records --with-flex <Resource>.
The generated module registers a namespaced donor in its selected native
registration hook; it does not import Flex runtime or implement another field
definition engine. The host binds the selected transaction admission and
Flex values participant; the owner supplies typed operations and cleanup.
This is a headless native profile; other profile combinations fail validation
until their adapters meet the same acceptance standard. Modules without
custom fields use the unchanged baseline. See
[uniform attached donor standard](../../crates/modules/flex/docs/README.md#uniform-attached-donor-standard).


For a newly generated native module, only `src/lib.rs` (facade) and
`src/module.rs` (metadata, migrations and runtime composition) are required
runtime source files at the root. Crate-private contract tests belong in
`src/tests/contract.rs` with a `src/tests/mod.rs` entrypoint; public API
integration tests belong in top-level `tests/`. Put persistence entities in a
private `src/entities/` module without public re-exports. Do not emit empty
responsibility slots. Backend source files have the reference ceiling of
32 KiB; any exception requires an explicit documented rationale.

Additional slots depend on **implemented responsibilities**:

- `domain/` — actual state machines and invariants, independent of persistence and transports;
- `dto/` — real owner command, query and response types;
- `entities/` and `migrations/` — actual owner mappings and concrete schema changes;
- `services/` — executable use cases and transactional ownership;
- `src/ports/` — transport-neutral local port requirements;
- `ports/src/` — published cross-owner contracts with a real consumer;
- `integrations/` — concrete adapters to another capability;
- `graphql/` — published GraphQL mapping into owner services/ports;
- `controllers/` or `rest/` — published HTTP transport mapping.

Error and event modules appear only with real owner error/event contracts.
A file containing only a comment, a no-op adapter, speculative search
projection, invented records table, or fake CRUD is **not** a layer.

The CLI must reject unexpected flags, repeated options and missing option values
instead of silently interpreting a partial request. Metadata printed into owner
docs and the central Markdown registry must be single-line and must not introduce
unescaped table separators. A headless module's implementation plan must describe
UI as absent, not as an unmounted draft.

`--no-db` must produce no entities, migrations or durable storage claims. A
DB request authorizes persistence through a named owner entity and defined
migration contract. `--with-db --entity <name>` selects a tenant-owned record
with localized titles. Add `--local-records` for an embedded, headless owner
with locale fallback, typed permissions and revision-checked edits. It emits
the two owner tables and no publication schema or capability adapters.
`--no-ui` must produce no UI packages or advertised
routes. `--ui admin|storefront|dual` requests UI, not an entitlement to publish
a Leptos/Next.js route without a working backend and transport contract.

**Created** means the files and requested composition were written;
**verified scaffold** requires successful appropriate compilation, module
registration, structural validation and tests. These do **not** imply
implemented business operations, FBA `boundary_ready` /
`transport_verified` or FFA `parity_verified`. Record actual readiness in
the owner implementation plan and only project evidenced states into the
registry. Known gaps must be declared in the owner README/plan. The current
generator preflights source and registration edits, shows their unified diffs
and apply preconditions in dry-run, and holds one workspace lock from planning
through recoverable apply.
Architecture lint runs before publish-metadata validation. Golden file-tree snapshots cover all four UI modes, with
renderer snapshots for the native manifest and both Leptos package variants.
The dedicated `Native Scaffold Matrix` workflow runs `cargo test -p xtask`,
generates headless/admin/storefront/dual modules in a disposable CI checkout,
requires each scaffold's architecture and metadata validation to pass, tests
all generated crates, and checks CSR/hydrate/SSR builds for both UI surfaces.
This is compile/structure evidence only, not proof of business behavior,
runtime integration or functional client parity.

### Current implementation gap

The [native scaffold delivery plan](../../xtask/docs/implementation-plan.md)
owns the current findings, prioritized work and acceptance gates. Generated
owner plans include FFA/FBA and release/data readiness; the central plan index
and both readiness boards are projections of that owner contract. An unverified
stateless identity declares `data boundary: none` and `DeniedMaintenanceOnly`,
without claiming executable release/rollback readiness.

Blog supplies both a physical layout and an accepted semantic reference
contract. The current generator primarily transfers the former: Blog's
semantic verifier is module-specific and is not a generic scaffold acceptance
gate. The [reference transfer assessment](../../xtask/docs/implementation-plan.md#blog-reference-transfer-assessment)
tracks applicable invariant tests, UI/content localization and FFA/FBA evidence
separately from generated identity/structure checks.

Planning inserts entries at parsed TOML keys, preserves existing source bytes,
and rejects conflicting identities, occupied keys and excluded workspace paths.
It also verifies each Markdown entry in its owning table or list and checks the
feature-gated Rust registration in `rustok-distribution::build_registry`.
Required registration postconditions run even when later validation is skipped.
Both preview and apply require the native crate and any generated Next Admin
package or dashboard route directory to be vacant and its parent to exist.
Apply rejects changed originals,
stages complete files and original backups, and claims its module directory and
source files exclusively. Process interruption can be recovered using
`scaffold --recover`; conflicts preserve the journal and affected targets for
reconciliation. The [scaffold recovery ADR](../../DECISIONS/2026-11-03-native-scaffold-recovery.md)
defines cooperating writers, supported filesystem operations and recovery limits.

The default `cargo xtask scaffold` renderer emits a minimal native runtime
and internal contract tests. With `--with-db --entity <name>` it also emits a
localized record owner with migrations, RBAC, revision-checked draft and
publication operations, transactional Outbox, a Search source and a host-bindable
Cache adapter. A wired persisted owner is included in the server and migration
CLI's composed inventory. The generator allocates the migration identity after
the existing migration history. Its integration test applies the owner migrations and exercises the
same Search audience executor the storefront uses, with a fixture-owned corpus.
`--ui admin|storefront|dual` for a draft creates Leptos FFA development
packages within the Cargo workspace, with independent core/model,
a shared transport-selection facade, two explicitly unavailable owner adapters,
`ui/leptos/mod.rs`, i18n and contract tests.
Drafts use `future_ui` and stay unmounted. With `--with-db --entity <name>
--admin-resource <Resource> --ui admin`, the generator declares `admin_only`
and mounts the record workspace in both admins. Leptos uses the manifest-driven
registry. The classic Next package owns its record and settings views and is
composed by the Next host. Both use the platform settings owner and the same
owner GraphQL documents. Verified FFA readiness still requires executable
evidence for the generated surface.
Successful publish metadata validation does not imply runtime or UI readiness.
The generator now previews complete manifest edits and restores planned files
when post-generation lint or metadata validation fails and recovery finds no
conflicts. Golden snapshots and the generated-crate matrix are enforced by the dedicated
`Native Scaffold Matrix` workflow; passing them still does not imply a working
domain service or live UI surface.

## Target Module Layout

Native platform modules use one responsibility-oriented physical vocabulary. Small
modules omit responsibilities they do not have; empty scaffolding is forbidden.
Large responsibilities become nested submodules below the owning slot rather than
new top-level naming conventions.

```text
crates/modules/rustok-<module>/
  Cargo.toml
  README.md
  CRATE_API.md                      public Rust owner contract when the crate publishes one
  rustok-module.toml
  contracts/                       published FBA/OpenAPI/GraphQL evidence, no runtime code
  docs/
    README.md
    implementation-plan.md
  src/
    lib.rs                         crate facade: docs, declarations, deliberate re-exports
    module.rs                      RusToKModule/MigrationSource/runtime registration
    error.rs or error/             owner error contract + public mapping when needed
    domain/                        state machines, value objects, invariant/policy code
    dto/                           owner request/response and command/query data contracts
    entities/                      persistence mappings when the module owns tables
    services/                      application/domain use cases and transactions
    ports/                         implementation-local port requirements
    integrations/                  adapters to SEO/reactions/index/translation/etc.
    migrations/                    owner migrations and dependency descriptors
    graphql/                       owner GraphQL adapters when published
    controllers/ or rest/          owner HTTP adapters when published
    runtime.rs                     optional narrow reusable runtime state; not admitted by the
                                   enrolled reference profile, which keeps the root at
                                   lib.rs/module.rs
    tests/                         crate-private contract tests needing private access
  tests/                           Cargo integration targets exercising the public API
  admin/                           optional module-owned Leptos admin UI adapter package
  storefront/                      optional module-owned Leptos storefront UI adapter package
  cli/                             optional external CLI adapter package
```

The responsibility meaning is normative:

| Responsibility | Canonical slot | Dependency rule |
|---|---|---|
| Module metadata, migration export, runtime capability/listener registration | `src/module.rs` | Composition only; no business policy |
| Pure domain state/invariants/policies | `src/domain/` | Must not depend on SeaORM, Axum, GraphQL, Leptos or `rustok-web` |
| Owner application/use-case logic | `src/services/` | May use domain/DTO/entity/port contracts; must not depend on transport frameworks |
| Stable cross-owner API | `ports/src/` | Add only for a real consumer boundary |
| Persistence mappings/migrations | `src/entities/`, `src/migrations/` | No transport ownership |
| Capability adapters owned by the module | `src/integrations/` | Adapt owner services/ports to another capability; do not become a second source of truth |
| GraphQL/HTTP | `src/graphql/`, `src/controllers/` or `src/rest/` | Thin mapping into owner services/ports |
| Crate facade | `src/lib.rs` | Documentation, module declarations and deliberate public re-exports only |

A responsibility may become a directory of feature submodules when it grows. Split
by stable behavior (for example commands, queries, repository/projection, policy)
rather than arbitrary numbered files. For modules enrolled as canonical references,
the layout verifier also keeps individual Rust source files bounded in both
`src/` and `tests/`. Backend, published ports, and CLI package files have a
32 KiB limit. FFA UI package files have a 40 KiB limit. A larger file requires
a documented verifier exception.

Do not add generic root dumping grounds such as `common.rs`, `misc.rs` or
`utils.rs` for unrelated behavior. A helper belongs with the responsibility whose
semantics it implements.

`rustok-blog` is the first canonical native-module reference implementation.
Its physical layout is checked by `npm run verify:module-source-layout`. Existing
modules adopt the target incrementally in bounded mechanical PRs and become strict
when enrolled in that verifier; historical layout is not an alternative standard.
An enrolled profile admits only `lib.rs` and `module.rs` at the source root: the
verifier fails on any other root-level `.rs` file, so `src/runtime.rs` is not part of
the reference layout. A runtime handle bundle that grows out of `module.rs` moves into
an existing responsibility slot instead of a new root file — `rustok-blog` keeps its
`runtime`-gated module-work registrations in `src/services/scheduler.rs`.

Shared/support libraries follow the same responsibility principles but are not
forced into module-only concepts. A shared crate keeps a thin `lib.rs` and uses
explicit `model/` or `types/`, `service/` or `runtime/`, `ports/`, and
`adapters/`/`integrations/` only when those responsibilities exist. It must
not invent `module.rs`, `rustok-module.toml`, migrations, or module lifecycle
registration merely to resemble a platform module.

The existing `rustok-module-template` renders standalone WASI Component Model
modules, not native server modules, and is not the reference for this physical
layout.

The `cli/`, `admin/` and `storefront/` directories are ownership-local
adapter packages. They sit next to the module for discoverability but are not part
of the domain crate. A production server build must be able to include the module
domain crate without linking the module CLI adapter.

Use these placement rules:

| Thing Being Added | Place It In |
|---|---|
| Domain state machine, value object or invariant | `src/domain/` |
| Owner DTO/command/query data contract | `src/dto/` |
| Application/domain service or transactional use case | `src/services/` |
| Cross-module stable backend port | `ports/src/` |
| Domain event | owner service/event module under the narrowest responsibility; extract `src/events/` when it becomes a real family |
| Module/runtime registration | `src/module.rs` |
| Module runtime handle bundle | `src/runtime.rs` in the general layout; the enrolled reference
profile admits only `lib.rs` and `module.rs` at the source root, so a bundle that grows out of
`module.rs` moves into an existing responsibility slot |
| Capability integration adapter | `src/integrations/` |
| GraphQL root/resolver/DTO owned by the module | `src/graphql/` |
| REST handler/DTO owned by the module | `src/rest/` or `src/controllers/` |
| OpenAPI/GraphQL/FBA evidence artifact | `contracts/` |
| Module-local backend roadmap and FFA/FBA status | `docs/implementation-plan.md` |
| Maintenance command provider | `cli/` adapter package |
| Server route mounting only | `apps/server` |

If a file starts mixing two rows from the table, split it before adding new behavior.

### File placement for reference capabilities

Use the owner's existing `snake_case` capability name for `<capability>` and
the existing command or query verb for `<operation>`. For example, `post` is an
aggregate and `preview_token` is a separate capability with its own lifecycle.
Small single-role modules use the file shown below. When a capability needs
multiple files, move its entrypoint to `<capability>/mod.rs` and use the fixed
role names. A directory entrypoint declares children and composes or re-exports
their API. Materialize each file only when the corresponding behavior exists.

| Responsibility | Canonical file |
| --- | --- |
| Value types and aggregate invariants | `src/domain/<capability>.rs`; a split uses `<capability>/mod.rs`, with `state_machine.rs` for an explicit lifecycle |
| Owner input and output types | `src/dto/<capability>.rs`; a split uses `<capability>/commands.rs` and `<capability>/queries.rs` for their respective types |
| Owner service entrypoint | `src/services/<capability>.rs` for one cohesive role, otherwise `src/services/<capability>/mod.rs` |
| Mutations and transaction boundaries | `src/services/<capability>/commands.rs`; extract a complex operation to `commands/<operation>.rs` |
| Read orchestration and pagination | `src/services/<capability>/queries.rs`; extract a complex operation to `queries/<operation>.rs` |
| Private persistence access shared by operations | `src/services/<capability>/repository.rs` when there is distinct storage access to share |
| Owner table mappings | `src/entities/<table>.rs` under private `src/entities/mod.rs` |
| Ordered schema changes | `src/migrations/m<YYYYMMDD>_<sequence>_<change>.rs`, exported from `src/migrations/mod.rs` |
| Published port and event contracts | `ports/src/` under the published owner capability |
| Local provider adapter and event construction | `src/integrations/<provider>.rs`, `src/events/<event>.rs` respectively |
| GraphQL roots and input/output mappings | `src/graphql/query.rs`, `src/graphql/mutation.rs`, `src/graphql/types.rs`; extract cohesive groups to `query/<capability>.rs`, `mutation/<capability>.rs` or `types/<capability>.rs` |
| HTTP handlers and schema | `src/controllers/<capability>.rs`, `src/controllers/authorization.rs` for shared HTTP request guards, and `src/controllers/openapi.rs`; an existing `src/rest/` slot follows the same internal roles |
| Crate-private contracts and public integration scenarios | `src/tests/contract.rs`, `src/tests/<capability>.rs`, `tests/<capability>.rs` or `tests/<target>/main.rs` with capability test modules beside it |
| Fixtures shared across integration targets | `tests/support/mod.rs` with responsibility files as needed |

Prefer the narrowest visibility that admits the real caller. Place transaction
orchestration in commands and let persistence operations receive that transaction
when they participate in it. Split by behavior before reaching 32 KiB. Apply the
same placements when moving a responsibility in an existing module, updating
its Rust wiring, transport schema references and verifier inputs together.
Preserve persisted migration identities and public contracts for a layout-only
move. Published migration sources follow the migration immutability contract.
Shared fixture modules use `tests/support/mod.rs` so Cargo reserves top-level
`tests/*.rs` and `tests/*/main.rs` entrypoints for executable suites.

### Storage and Page Builder reference variants

Use **one native layout** with two independent capability choices. Storage here
means the module owns a durable schema. Builder here means it contributes to the
existing Page Builder / Fly contract. UI participation remains a separate choice.

| Owner storage | Page Builder / Fly | Reference behavior and applicable files |
| --- | --- | --- |
| No | No | A deterministic operation in `domain/<capability>.rs`; add DTOs or service/transport entrypoints only if called. Test success, invalid inputs and context at the exposed boundary. |
| No | Yes | A widget/preview consuming typed input or another owner's API. Add the builder consumer manifest and actual bindings below. If persistence is involved, bind the authoritative external owner explicitly. |
| Yes | No | An owned command and query backed by `entities/`, `migrations/` and `services/<capability>/`. Verify tenant constraints, revisions, migrations and transactional effects on the supported profiles. |
| Yes | Yes | The persisted slice plus an owner-backed builder contribution. Verify preview and each declared edit/publish operation through the same owner commands, with the documented disabled-provider behavior. |

For a builder consumer, publish the descriptor and typed contribution data in
`rustok-module.toml` under `[fba.builder_consumer]`. Use
`src/integrations/page_builder.rs` for a real backend adapter to builder ports,
`admin/src/core/page_builder.rs` for pure editor state and policy, and
`admin/src/ui/page_builder.rs` for render/binding code when a module-owned
component is needed. Place UI calls in the existing `transport/` facade and
its native/GraphQL adapters. Apply the same FFA split under `storefront/` for
an implemented storefront contribution. Use the existing Fly contribution
and host registration contracts, with Next.js bindings for equivalent live
capabilities. See the [Page Builder owner contract](../../crates/modules/rustok-page-builder/docs/README.md)
and the [UI package implementation guide](../UI/module-package-implementation.md).

The Page Builder provider owns authoring capabilities and Fly owns the document
model. The content owner supplies the store, revisions and publication effects.
An independent widget can operate without authoring or persistence. A module
without builder participation omits its manifest descriptor, builder bindings,
and builder dependencies.

### Connecting platform capabilities

Start with the owner command or query and the observable behavior it requires.
Use `src/integrations/<provider>.rs` for an adapter to another capability and
`src/module.rs` for module-local registration when the provider requires it.
Resolve the existing public contract before adding dependencies to `Cargo.toml`,
manifest declarations, or distribution composition. The selected host composes
the binding. Owner services retain authorization and transaction decisions.

| Need | Implementation and registration | Verify |
| --- | --- | --- |
| Cache a repeatable read | Use `rustok-cache` and `CacheKeyBuilder` in `src/integrations/cache.rs` when a distinct adapter is needed. Include tenant and every dimension that changes the result, such as locale, channel, visibility scope or revision. Connect invalidation to committed owner changes using the documented cache contract. | Cross-scope isolation, invalidation after commit, no invalidation on rollback, and the documented behavior when the backend or invalidation fails. [Cache contract](../../crates/modules/rustok-cache/README.md) |
| Authorize an owner action | Check the canonical `rustok-api` permission and typed `rustok-core` security context at the owner service. Use `src/services/<capability>/commands.rs` or `queries.rs`; factor shared owner scope checks into `src/services/rbac.rs` when needed. Follow `rustok-rbac` for authoritative permission resolution. Transport guards can reject early. | Cross-tenant denial, own versus all scope, and equivalent decisions through native and headless entrypoints. [RBAC contract](../../crates/modules/rustok-rbac/CRATE_API.md) |
| Materialize structured records for filtering and sorting | Implement the applicable `rustok-index` schema, mutation and `IndexSource` contracts in `src/integrations/index.rs`. Compose the source and its replay path through the selected runtime. Keep owner data and writes with the source module. | Tenant isolation, stale revisions and deletions, deterministic pages, and replay convergence. Use the Index runtime's supported database profile. [Index contract](../../crates/modules/rustok-index/CRATE_API.md) |
| Make owner content searchable | Put the owner projection adapter in `src/integrations/search.rs`. Native sources implement `rustok_search_ports::embedded::SearchProjectionSource` and register their factory through the runtime extensions in `src/module.rs`. A data-only producer needs only the default `rustok-search-ports` contract. Read current owner state under the required visibility rules. Use the Search query port for consumers. Connect committed changes to the applicable reindex contract. | Publish, hide, delete and locale changes converge in Search. Public queries respect tenant, locale, channel and visibility. [Search contract](../../crates/modules/rustok-search/CRATE_API.md) · [Blog registration](../../crates/modules/rustok-blog/src/module.rs) · [Blog owner commands](../../crates/modules/rustok-blog/src/services/post/commands.rs) |
| Filter an owner-operated table by text | Apply `rustok_core::table_search::TableSearch` to an owner column in the list repository. Keep tenant authorization, live record visibility, localized readback and ordering with the owner. | Test drafts, literal symbols, multiple matching translations and tenant isolation. Count and page use the same filtered owner snapshot. [Foundation contract](../../crates/libs/rustok-core/README.md#responsibilities) |
| Attach or display a media asset | Use the `rustok-media` public read/write ports through `src/integrations/media.rs` when an adapter is needed. Store the asset reference in owner state. Where references must retain the asset, define admission, retain/release ordering and retry behavior with the Media owner. | Cross-tenant and wrong-scope assets are refused. A retained asset cannot be deleted. Replace/delete failure and retries preserve or recover the reference correctly. [Media contract](../../crates/modules/rustok-media/CRATE_API.md) · [Product example](../../crates/modules/rustok-product/docs/media-reference-retention.md) |
| Publish a durable effect | Define the event in its canonical owner and use `rustok-events` with `rustok_core::events::TransactionalEventBus`. The host supplies the publisher for its selected delivery profile. Publish within the owner mutation's transaction. Register actual listeners in `src/module.rs` when applicable. | Rollback exposes neither state nor its event. Delivery, retry, and restart preserve the owner invariant. [Event flow contract](../architecture/event-flow-contract.md) |
| Add a localized UI or localized content | Bind UI to the host effective locale through `rustok-ui-i18n`, `src/i18n.rs` and `locales/*.ftl` in the Leptos package. Keep localized content and its read/write provenance in owner contracts and storage. | Interface catalog keys and variables match. Read fallback preserves provenance and cannot silently become a write locale. [i18n contract](../architecture/i18n.md) · [FFA files](../UI/module-package-implementation.md#required-file-structure) |
| Extend an explicit domain entity with custom fields | Register the namespaced entity with its owner; use selected `flex-ports` and the common schema, policy and native value semantics in `src/integrations/flex.rs` when an adapter is required. New donors reuse the generic definition store, keep aggregate admission/write/lifecycle with the owner and never call backend GraphQL or copy definition CRUD. Flex is opt-in. | Exact tenant, entity and locale proofs; invalid/absent selected provider, atomic rollback, definition races and capacity, bounded reads, deletion and translation cleanup. [Uniform Flex donor standard](../../crates/modules/flex/docs/README.md#uniform-attached-donor-standard) |
| Contribute to Page Builder / Fly | Use the [builder consumer file placement](#storage-and-page-builder-reference-variants) and the manifest's `[fba.builder_consumer]` contract. Bind actual owner operations and record the disabled-provider behavior. | Preview and each declared edit or publish operation exercise the real binding. Verify the documented behavior when the provider is disabled. [Builder contract](../../crates/modules/rustok-page-builder/docs/README.md) |

Put reusable integration instructions in this guide. In module source, add short
comments at the real binding or transaction that explain owner-specific ordering,
authority or failure constraints. Record the actual operation, provider, binding,
expected failure and verification result in the module's implementation plan.
Use the [reference evidence matrix](./module-backend-verification.md#applicable-reference-evidence)
for applicable tests and compile/run evidence.

## Static native architecture verification

The supported static entrypoint for a registered local native module is
`cargo xtask module lint <slug>`. It invokes
`scripts/verify/verify-module-source-layout.mjs --module <slug>`, which
runs the generic rules in `scripts/verify/native-module-layout.mjs`.
For an embedded native provider, use `cargo xtask module lint <slug> --embedded`
to check the same layout against its local identity.
Blog-only reference assertions remain separate and must not become universal
requirements.

For legacy root `contract_tests.rs` and `openapi.rs`, lint reports the target
file to move or merge into. The existing `rest/` slot is respected. Owners apply
the move with its module declarations and callers in the same change.

The generic lint checks source layout and nested module wiring, Cargo/module identity, entry type,
registration placement, private persistence entities, test location, dependency
direction, bounded Rust file sizes, FFA package structure, and consistency
between `module.ui_classification`, UI package presence and
`[provides.*_ui]`. A `future_ui` package remains an unmounted draft, not a
live UI surface. Publish validation permits a physical admin/storefront
package without `[provides.*_ui]` or support metadata only when the manifest
explicitly says `future_ui`; even then, its Cargo package name must match
`rustok-<slug>-admin` or `rustok-<slug>-storefront`. This preserves package
identity without advertising a live route. `no_ui` forbids UI packages, while
`admin_only`, `storefront_only` and `dual_surface` require the corresponding
actual package and live manifest declaration.

The generic lint recognizes all six manifest classifications, including
`capability_only`, and distinguishes live UI surfaces, unmounted
`future_ui` drafts, and manifest-declared UI support sub-crates. Support
sub-crates are not routes and do not inherit the surface package layout.
Unknown source directories, empty or unwired responsibility slots,
thin backend/FFA facades, optional `runtime.rs` / `error.rs` wiring,
transport-neutral DTOs and ports, persistence-only entity dependencies,
framework-independent FFA models/core, symlinked module paths/source trees,
comment-only dependency/registration markers, and UI components that bypass
their transport facade fail closed.

There is one architecture-lint owner: `native-module-layout.mjs`.
The former standalone `verify-native-module-architecture.mjs` duplicate has
been removed; its applicable checks now live in the shared validator.
`module validate` still checks publish metadata and registration, not
architecture. Static lint checks structural Next.js package and route wiring
for live UI surfaces, but does not prove compilation, tests, functional
Next.js/Leptos parity, native or GraphQL transport execution, or FBA/FFA
readiness. Those require independently recorded evidence.

```bash
cargo xtask module lint <slug>
cargo xtask module validate <slug>
node --test scripts/verify/native-module-layout.test.mjs
```

## Canonical reference invariants

Physical conformance is necessary but not sufficient. Enrolled reference modules
also follow [the canonical native module reference contract](../../DECISIONS/2026-09-18-canonical-native-module-reference-contract.md).

In particular:

- request/runtime tenant context is authoritative on reads and writes;
- runtime locale fallback never becomes stored write provenance;
- nullable edits use explicit `Patch<T>` semantics;
- aggregate revisions are predecessor-bound CAS inputs, not optional hints;
- persistence entities are strictly private; cross-module transactions execute via typed
  in-transaction owner commands (as demonstrated by `rustok-blog` orchestration commands in `services::orchestration`);
- lifecycle commands execute the domain transition table;
- derived projections do not mutate owner business revisions;
- public transports use owner-safe/redacted error mapping;
- integrations call owner service/port seams instead of rebuilding policy from entities;
- pagination is deterministic and every published input field has behavior.

### Module-owned UI adapter profile

Module-owned `admin/` and `storefront/` crates use a UI-specific profile rather
than pretending to be backend domain crates:

```text
src/
  lib.rs
  model.rs
  i18n.rs
  core/
    commands.rs
    presentation.rs
    tests.rs
  transport/
  ui/
    components.rs
    leptos.rs
```

Only responsibilities that exist are materialized. The Blog reference uses a
40 KiB source ceiling for module-owned UI files; split by responsibility, never
by arbitrary numbered chunks. UI translation bundles describe available
interface copy, not allowed content locales.

## `lib.rs` and Module Wiring

`lib.rs` should expose module entrypoints and owner-owned public contracts. It should not
contain business logic, request parsing or host-specific runtime assembly.

Use `RusToKModule` for module metadata, migrations, health and runtime extension
registration. If the module provides a shared capability, register it through
`register_runtime_extensions(...)`; do not require the host to manually know every concrete
provider.

## Runtime Helpers

Use the narrowest runtime contract that fits the boundary:

- `HostRuntimeContext` for module-owned Leptos `#[server]` adapters.
- `ServerRuntimeContext` or a narrow server state for host-owned request handlers.
- module-local `*HttpRuntime` / `*GraphqlRuntime` structs for owner-owned HTTP or GraphQL
  adapters that need explicit handles.
- `rustok-runtime::require_shared` for repeated typed shared-handle lookup once a helper is
  needed in multiple backend adapters.
- `rustok-runtime::RuntimeComposition` when an external CLI provider needs a host-neutral
  composition of an optional DB, typed host handles and settings. The settings value is a
  JSON snapshot; do not make `rustok-runtime` depend on `apps/server::RustokSettings`.
- The standalone CLI bootstrap reads `RUSTOK_SETTINGS_JSON` and connects
  `RUSTOK_DATABASE_URL` or `DATABASE_URL`; a module provider must still fail explicitly when
  its required handle is absent.

Do not pass full host contexts into domain services. Convert request/runtime state at the
adapter boundary and pass explicit handles into services.

Use `rustok-runtime` only for executable runtime helper behavior. Do not move request DTOs,
port DTOs, FBA descriptors, HTTP response mapping or domain errors into it. If a helper is
used only once in a module adapter, keep it local until the second real consumer appears.

## HTTP Adapters

HTTP handlers should be thin:

1. extract state, tenant/auth/locale/channel context and request payload;
2. enforce permission through the shared RBAC/security layer;
3. call module-owned service or port;
4. map the result through `rustok-web`.

For JSON responses use:

```rust
use rustok_web::json_response;

async fn handler(...) -> crate::error::Result<axum::response::Response> {
    Ok(json_response(response_dto))
}
```

The active host is Axum-only; module routes use the manifest-declared
`axum::Router` entrypoint and `rustok-web` response helpers.

Use `rustok-web::HttpError` / `HttpResult` only for HTTP boundary errors. Domain errors
belong to the module and should be mapped at the adapter boundary.

`rustok-web` owns response/error helpers, not a new business policy layer. It
may format JSON, status codes and HTTP envelopes. It must not
decide inventory, checkout, RBAC, tenant lifecycle or other module behavior.

## GraphQL and Server Functions

GraphQL roots, DTOs and resolver policies belong to the owning module whenever the surface
is module-owned. The host composes roots; it does not own module resolver logic.

Leptos `#[server]` adapters must:

- read host data through `HostRuntimeContext`;
- call module-owned typed APIs;
- preserve GraphQL or REST parity when the surface is public/headless-capable;
- document any native-only operator/bootstrap exception in the module plan.

Do not duplicate business logic between GraphQL, REST and `#[server]`. They should call the
same services or ports.

## Ports and FBA Metadata

First identify the [operation, audience and compatibility promise](./module-backend-architecture.md#publishing-a-contract).
Trace registration through the actual selected provider to a consumer.
For optional pairs follow the [binding example](../architecture/overview.md#runtime-composition).
For outside suppliers run the [independent fixture](./module-backend-verification.md#external-contract-evidence)
before claiming support.

Add a port when another module, host, CLI provider or external boundary needs a stable
contract. A port must define:

- typed request/response DTOs;
- `PortContext` and `PortError` mapping;
- read/write policy through `PortCallPolicy`;
- tenant, actor, locale, channel, idempotency and deadline semantics as applicable;
- provider/consumer metadata and evidence when promoted in FBA readiness.

Use `rustok-fba` for descriptors and topology metadata. Do not invent local JSON shapes that
duplicate `rustok-fba` concepts.

Keep FBA artifacts close to the module:

- source descriptors live in the module crate;
- generated/static evidence lives in `contracts/`;
- status and verification notes live in `docs/implementation-plan.md`;
- central status lives in `docs/modules/registry.md`.

Do not promote FBA status just because a descriptor type exists. Promotion requires an
actual provider/consumer boundary, error mapping, fallback policy and verification evidence.

## CLI Adapters

If a module needs operational commands:

- keep domain APIs in the module crate;
- place command adapter code in a separate module-local `cli/` package;
- depend on `rustok-cli-core` from the adapter, not from domain core;
- return machine-readable `CommandOutcome` values;
- expose a factory accepting `&RuntimeComposition` so the provider can capture DB/settings/
  handles during CLI composition;
- keep stdout, prompts, `clap` and process exit behavior outside domain services.

The HTTP server must not link module command providers into the production runtime.

The platform `rustok-cli` runner loads module-local providers through
[`rustok-cli-registry`](../../crates/utils/rustok-cli-registry/README.md). A
module publishes its provider through
[`[provides.cli]`](../modules/manifest.md#providescli). The selected distribution's
generated registry composes those providers.

The local package name is `<owner-package>-cli`. Use `cli/src/lib.rs` for module
declarations and re-exports, `provider.rs` for the command provider and dispatch,
and `commands/` for actual operations. Add `runtime.rs` when commands share a
runtime binding. Keep adapter tests under `cli/src/tests/` and wire
`tests/contract.rs` through `tests/mod.rs`.

`cargo xtask module lint <slug> --cli` checks the native layout and requires
this local CLI package. Ordinary lint checks the CLI layout whenever the
module declares a provider or contains a CLI subpackage.
Verify discovery and behavior through the platform runner for published commands.

Use [`cargo xtask module scaffold-cli`](../../xtask/README.md#attach-a-module-local-cli)
to attach the first adapter to a registered native module. Supply the implemented
operation adapter and its contract tests. The generator applies the package and
registry changes in one recoverable source transaction. Source and publish
metadata validation run before commit. Compile the package and run the command
through the selected distribution for execution evidence.

## Data and Migrations

Follow the shared database and i18n contracts:

- every tenant-owned table has `tenant_id`;
- localizable display text lives in translation/body tables;
- migrations are module-owned and exported through the standard migration source;
- cross-module migration ordering is explicit through dependency descriptors;
- events use registered typed payloads and the host-selected transactional Events publisher when write consistency matters.

Do not store canonical state only in audit JSON, display labels or transport-specific
payloads.

## Documentation Updates

When backend contracts change, update in the same change:

- module-local `README.md`;
- module-local `docs/implementation-plan.md`;
- central docs in `docs/architecture/*` or `docs/backend/*` when the platform contract changes;
- `docs/modules/registry.md` for FFA/FBA readiness changes;
- verification scripts when a guardrail is needed to prevent drift.

Documentation must describe the actual code state and the active architecture.
