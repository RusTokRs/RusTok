---
id: doc://docs/UI/module-package-architecture.md
kind: project_overview
language: markdown
status: active
---

# Module UI Package Architecture

Read this document when **designing a new UI package** or **changing the structure** of an
existing one. It explains *why* the architecture is the way it is.

For the concrete file layout and code rules, see
[Module UI Package Implementation](./module-package-implementation.md).
For verification commands, see [Module UI Package Verification](./module-package-verification.md).

---

## What Is FFA

**FFA — Fluid Frontend Architecture** is the RusTok-specific model for
framework-separated **Rust UI**: pure core/model, transport facade and a
replaceable Leptos adapter (SSR/hydrate or CSR/headless). Dioxus is a planned
second Rust render adapter that will reuse core/model and transport.
Classic React/Next.js modules are independent UI implementations owned
inside their Next hosts; they do not execute or implement the FFA Rust layer.

Full definition: [`docs/research/fluid-frontend-architecture.md`](../research/fluid-frontend-architecture.md)

The core claim for Rust FFA is that switching Leptos SSR/hydrate to
CSR/headless changes only the selected transport, not domain presentation
logic or the Leptos components. A later Dioxus render adapter shares the
same pure state and backend facades but provides its own components.
A classic Next.js host independently composes React components and routes.

---

## Independent packages and deployment

The [extension profile](../modules/module-authoring.md#select-an-extension-profile)
determines which contributions a host can admit. Native UI packages are
selected for a build. Artifact UI uses validated descriptors interpreted by
the host. A guest permission cannot install arbitrary application code.

Record backend, admin and storefront placement independently. Test the
actual mounted Leptos routes and headless transport, and the equivalent
Next.js GraphQL or REST routes. Compare supported actions, results,
locales, permissions, error handling and stale-data removal after revocation.
Next.js owns its React implementation. Rust `core/model/transport` sharing
applies within Rust UI. If a surface reports topology, distinguish requested
configuration from observed versions and readiness. Displaying a provider
does not imply it can be changed live.

## Shared domain capability used by multiple surfaces

The [Auth-owned client decision](../../DECISIONS/2026-11-13-auth-owned-client-ffa-boundary.md)
applies this ownership rule. When admin and storefront need the same domain client lifecycle, the domain module
may own a shared capability package next to its surface packages. Auth uses
[`rustok-auth/ui`](../../crates/modules/rustok-auth/ui/README.md): one `core` /
`model` / `transport` / `ui::leptos` boundary is consumed by both hosts and
`rustok-auth/admin`. This capability is not a separately mounted storefront page,
so page routes and locale catalogs remain with the admin surface. It must not pull
the server-heavy backend into WASM, create a second provider, or infer server
authorization from browser state. Feature propagation and real host behavior must
be checked independently.

## The Three-Layer Split

Every module-owned Leptos UI package is decomposed into three layers:

```
core              — framework-agnostic domain logic
transport/        — transport adapters (native server functions + GraphQL)
ui/leptos         — thin Leptos render/bind adapter
```

### Why three layers?

**`core` is framework-agnostic** so that when the platform moves from Leptos to Dioxus,
only a new `ui/dioxus.rs` render adapter needs to be added alongside `ui/leptos.rs`. View-models, state transitions,
validation, and display policy are reused unchanged across frameworks and across transport
profiles.
Framework-agnostic UI route/query contracts (`UiRouteContext`, `UiRouteQueryUpdate`,
`UiRouteQueryIntent`), input normalization, and busy-key helpers live in `rustok-ui-core`,
not in `rustok-api`.

**`transport/` hides adapter selection** so that `ui/leptos.rs` calls
`transport::fetch_something()` without knowing whether the current runtime is SSR/hydrate
(uses native `#[server]`) or CSR/headless (uses GraphQL). In small packages this may be a
single `transport.rs`; in larger packages it should be a `transport/` directory. The UI
layer is transport-blind either way.

**`ui/leptos.rs` contains only binding code** — `#[component]`, `view!`, signals, resources,
effects. It has no business logic, no request construction, no CSS class policy. This keeps
the Leptos-specific surface as small as possible, which is what makes framework migration
incremental.

---

## Symmetric Architecture vs Identical Structure (Admin ↔ Storefront)

Admin and Storefront must have **symmetric architecture**, but **not completely identical file structures**.

A developer transitioning between `admin/` and `storefront/` must immediately recognize the layering, but must never encounter artificial file duplication or empty placeholders created merely to mirror directories.

### The Architectural Formula
$$\text{Shared Domain \& Contracts} + \text{Parallel Feature Architecture} + \text{Independent Presentation}$$

- **100% architectural consistency:** Both surfaces strictly follow FFA three-layer separation (`core`, `model`, `transport`, `ui`), dual-path transport abstraction, typed error handling, and canonical UI primitives (`rustok-grid`, design tokens).
- **100% domain consistency:** Domain aggregates, validation invariants, commands, and backend schemas are sovereignly owned by the backend crate (`crates/modules/<module>/src/dto/` and `domain/`). UI surfaces consume those contracts and define only transport-neutral view-models in `model.rs`.
- **0% forced structural duplication:** No mirroring files for the sake of symmetry.
  - **Admin** focuses on *operator workflows*: management tables, entity filters, wysiwyg/rich-text editors, lifecycle transition commands, and moderation queues.
  - **Storefront** focuses on *customer UX*: catalog grids, post cards, cursor-based pagination, reading time computation, social sharing, and SEO metadata.

### 5 Mandatory Rules for Scaffolding and Module UI

1. **Structural Parity:** All UI packages organize along identical FFA principles (`core/`, `model.rs`, `transport/`, `ui/`).
2. **No Artificial Symmetry:** Never create dummy files, empty folders, or speculative abstraction layers just to make the Admin and Storefront trees match 1:1.
3. **Single Source of Truth:** Business rules, schemas, and mutation logic reside exclusively in the backend owner crate. UI view-models derive from them.
4. **Independent UI Evolution:** Admin and Storefront can evolve, optimize, and refactor their presentation components independently without breaking the other surface.
5. **Feature Isolation:** UI features interact across module boundaries only through declared capability ports and public transport facades.

---

## Dual-Path Transport Model

The RusTok transport contract is always dual-path. Full spec:
[`docs/UI/graphql-architecture.md`](./graphql-architecture.md)

```
ui/leptos.rs
  └─► transport::fetch_x()          (facade, transport-blind)
        ├─ SSR/hydrate profile:      native_server_adapter  →  ServiceLayer  →  DB
        └─ CSR/headless profile:     graphql_adapter        →  /api/graphql
```

Both paths must work. Neither cancels the other.

| Situation | Rule |
|---|---|
| Adding a `#[server]` path | GraphQL path stays; both coexist |
| SSR monolith deployment | `native_server_adapter` is preferred |
| CSR/Trunk debug | `graphql_adapter` is used; `/api/fn/*` must not be required |
| Classic Next.js host or mobile client | Uses public GraphQL/REST; not a Rust FFA adapter and never calls `#[server]` |

Dual-path native and GraphQL adapters remain the default. An unmounted
`future_ui` draft or live surface may use a single adapter only when the missing
counterpart and parity/exemption plan are documented in
`docs/implementation-plan.md`: GraphQL-only is allowed for headless-compatible
work with a parity plan; native-only is limited to internal operator/bootstrap
surfaces with no GraphQL/REST contract yet. The generic native-module lint
enforces the documented exception and rejects live adapters that still return
the scaffold's `MissingOwnerContract` error or contain `todo!` /
`unimplemented!` stubs.

The reason for both paths: in monolith deployment `apps/admin` and `apps/storefront` run
same-origin with `apps/server`, so native server functions provide a short internal Rust
path. But independent headless clients (Next.js, mobile, external integrations) always use GraphQL/REST
and must not depend on Leptos runtime.

Shared transport path/error evidence and build-profile selected transport orchestration for module facades belongs
in `rustok-ui-transport`. Module packages may keep domain-specific transport policy locally,
but should not duplicate generic transport path, result, native/GraphQL error evidence types
or `execute_selected_transport` selected-path wiring.

---

## Dioxus-Readiness

The three-layer structure is designed so that a Dioxus migration never touches `core` or
`transport/` or the `transport.rs` facade. Only `ui/leptos.rs` is replaced.

Rules that keep a package Dioxus-ready:

1. `core.rs` / `core/` must contain **zero `leptos::*` imports**. CI enforces this.
2. The transport facade public API uses transport-neutral domain types, never Leptos types.
   These types usually live in `model.rs`, but small/bootstrap packages may keep them in
   `core.rs` or `transport.rs` when no shared DTO module is needed.
3. `ui/leptos.rs` contains only Leptos binding — no business logic, no request building.

When Dioxus is introduced, a new `ui/dioxus.rs` is added alongside `ui/leptos.rs`. The
Leptos adapter is not deleted — both coexist until the host migration is complete.

### FFA GraphQL Client Boundary

`transport/graphql_adapter.rs` uses `rustok-graphql`, the framework-agnostic GraphQL HTTP client.
Leptos-specific resources, signals, and effects remain in `ui/leptos.rs`; they call the
module transport facade and must not move into transport/core code. The platform does not
retain a generic reactive GraphQL hooks crate without a concrete shared consumer.

When Dioxus is introduced, its resource bindings call the same module transport facade. The
facade remains unchanged because GraphQL request execution is already framework-neutral.

**Current target state:**
```
ui/leptos.rs -> transport/mod.rs -> graphql_adapter (rustok-graphql) -> /api/graphql
ui/dioxus.rs -> transport/mod.rs -> graphql_adapter (rustok-graphql) -> /api/graphql
```

Migration plan: [`docs/research/dioxus-ffa-ui-migration-plan.md`](../research/dioxus-ffa-ui-migration-plan.md)

---

## Host vs Module Ownership

### Host apps (`apps/admin`, `apps/storefront`) are composition roots

They are responsible for:
- shell, routing, navigation, RBAC guards
- mounting module-owned packages via generated registry (`build.rs`)
- providing `UiRouteContext`, locale context, auth/session, tenant scope

They are **not** responsible for:
- module-specific CRUD or business workflows
- domain logic that belongs to a module
- knowing about module-internal transport or core

**Current state:** Host and module catalogs use `rustok-ui-i18n`. Leptos hosts own only
the reactive propagation of a host-provided effective locale; they do not own message
parsing, fallback, formatting, or catalog generation.
Module-owned UI packages use `rustok-ui-i18n` (`UiMessages`), which resolves
messages against host-provided `UiRouteContext.locale` without any framework coupling.
`UiRouteContext` itself is a framework-agnostic UI contract from `rustok-ui-core`.
Because `UiMessages` operates entirely on plain Rust types, it is universally reusable
across Leptos, Dioxus, or any other UI framework without adapter crates.

If module business UI ends up inside `apps/admin/src/` (outside of
`src/widgets/app_shell/` or `src/shared/`), that is an ownership violation.

### Module UI packages own their domain surface

A module-owned UI package lives in `crates/modules/rustok-<module>/admin/` or
`crates/modules/rustok-<module>/storefront/`. The host mounts it through manifest-driven wiring
(`rustok-module.toml`) and passes context — it never pulls internal logic out of the package.

A UI package must not place another module's logic inside itself. If it needs data from
another module, it consumes that module's public transport contract only.

Host-level FFA slices (navigation policy, header route/link policy) are enforced by
`npm run verify:frontend:host-ffa-contract`.

### Optional integrations inside module editors

The module that owns the edited object owns its screen and normal workflow.
Put actions and fields from an optional capability on that screen. Reuse the
capability's public commands, queries and UI helpers. The capability owner
defines its inputs, validation, permissions and persistence. The host selects
and binds implementations through existing composition. [Runtime registration ADR](../../DECISIONS/2026-04-20-module-runtime-extensions-for-capabilities.md)

- Show the integration only when its implementation is available in the
  serving composition, the required modules are effectively enabled for the
  current tenant, any integration setting permits it, and the caller can use
  the operation. Apply read, edit and execute grants separately. Resolve
  availability through existing effective-policy and owner capability contracts.
- When a prerequisite is unavailable or the caller loses access, remove the
  integration's controls and stop their requests. Clear rendered integration
  data and ignore responses from the previous context when tenant, object,
  permissions or enablement changes. The server rechecks authorization and
  current policy for every request, including writes submitted by a stale UI.
  A failed request for an available integration leaves the base editor usable.
- Disabling a capability preserves its settings and saved values for later
  authorized use. Ordinary editing and committed owner data remain available.
  An explicit uninstall or purge follows its own lifecycle contract.
- Apply the same availability and ownership rules in Leptos and Next.js. Verify
  the base workflow with the capability absent, disabled and denied. Verify
  recovery of saved values after re-enable and exercise the real server command.

**AI.** Put actions such as generating localized product copy and creating a
Media image in their owner screens. An authorized user action invokes the AI
task. AI owns inference and the task result. Product or Media persists the
output through its own contract. Turning AI off hides AI actions and their
inputs. Product text and existing Media assets remain ordinary owner data.
AI admin owns provider setup, task configuration and run diagnostics.
[AI integration contract](../../DECISIONS/2026-12-12-ai-owner-bindings.md)

**SEO.** Put the per-object SEO section inside the Pages, Product, Blog or
Forum editor. SEO provides the shared fields, validation, metadata precedence,
and storage for explicit overrides keyed by tenant and target, with per-locale
values for localized fields. The
entity owner supplies its ID, locale, route and canonical content or fallback
data. It remains responsible for editing and publishing that content. SEO
admin owns defaults, templates, redirects, sitemaps, diagnostics and bulk
operations. Turning SEO off hides the section and disables SEO-specific
operations. The object and its base title, content and accessibility data
remain available. Saved overrides are preserved for re-enable.
[SEO contract](../../crates/modules/rustok-seo/docs/README.md#entity-seo-authoring)

**Accounting and Digital Keys.** Digital Keys owns the inventory screen.
Accounting owns posting rules and journal documents. When both modules are
enabled, the authorized operator can post and inspect the linked journal. Flex
enables annotation editing on that journal. Removing either capability's
availability hides its controls while inventory, receipt and issue keep
working. [Digital Keys operator contract](../../crates/modules/rustok-digital-key/docs/README.md#accounting-workspace)

---

## UI scaffolding: request is not readiness

The native generator's `--ui admin`, `--ui storefront`, and `--ui dual`
options request module-owned surfaces. They do not establish functional routes,
transport coverage, parity or FFA status. No UI route or `[provides.*_ui]`
entry should be published for placeholder CRUD or missing owner operations.
When the backend contract is not implemented, the owner README and plan must
describe UI as pending instead of rendering demo records or log-only actions.

When real operations exist, a generated Leptos UI adapter uses a thin `lib.rs`,
transport-neutral `model`, pure tested `core`, working `transport`, render-only
`ui`, and interface-copy-only `i18n`. The adapter cannot substitute
an empty transport facade for the two real native/GraphQL paths, subject to the
documented operator/bootstrap exception. `--no-ui` means no UI packages.

A live module-owned UI surface in RusToK requires both its Leptos FFA package
and the corresponding classic Next.js package/route wiring. The manifest
declares `next_package` and `route_segment`; generic native-module lint checks
that the package exists, is imported by the Next host module registry, and is
imported by its declared route page. This is structural wiring evidence only:
it does not prove functional parity for data, authorization, locale, or
transport behavior. The Leptos and Next.js packages remain separate
implementations and are not generated from one another. An unmounted
`future_ui` draft is not a live surface and does not require Next.js wiring.
With a persisted record and an explicit platform admin resource, `--ui admin`
installs both host bindings. The module manifest drives the Leptos registry,
and the Next host imports the module's side-effect-only `/register` entry for
navigation. Both bindings use the matching module slug for availability.
The generator derives Records, Settings and Record settings from one page list.
A registered group is shown only when the owner's effective policy enables
its module for the current tenant and the operator passes the host's access
checks. Enabling a module does not generate a page or mount a package that is
absent from the deployed build. Backend-only modules, identity-only
`future_ui` packages and reviewed Alloy design drafts therefore have no
sidebar entry. When a screen is ready, wire its manifest, route and registry
entry before building the affected hosts. A route nested under another
module's section must still check the module that owns the screen.
The settings operation checks `modules:manage` for the current actor.
The persisted `--ui storefront` profile mounts a route and a separate slot
link in both hosts. `--ui dual` with a persisted record and an explicit admin
resource mounts both admin and storefront pairs. Identity-only UI packages
remain in the `future_ui` profile. The public feed, search and selected-record
view share the owner's trusted tenant, locale and channel boundary.

An admin root page or child page may declare `nav_label_key` alongside its fallback
`nav_label`. The Leptos host resolves the key through the package's public
`translate_ui(Option<&str>, &str, &str) -> String` accessor using the effective
locale. The package owns its Fluent catalogs. The generated Next package
registers the corresponding `app.nav` keys, which reference projections of
the same messages in the host catalog.

## What Counts as a Correctly Structured UI Package

A module UI package is considered correctly structured when:

- `model.rs` exists as a non-empty, framework/transport-independent owner/view-model seam
- `core.rs` / `core/` exists, is wired from `lib.rs`, and has no `leptos::*` imports
- `transport/mod.rs` or `transport.rs` is the only facade consumed by `ui/leptos.rs`
- `ui/leptos.rs` calls only `transport::*` functions, never raw adapter internals
- Both `native_server_adapter` and `graphql_adapter` exist for target dual-path packages.
  A single-adapter package must be documented as a current exception in the module
  implementation plan: GraphQL-only means native parity is pending; native-only is allowed
  only for internal operator/bootstrap surfaces with no GraphQL/REST contract yet and must
  carry an explicit parity or exemption note.
- Effective locale comes from `UiRouteContext.locale` passed by the host — no package-local
  fallback chain
- Selection state uses typed `snake_case` URL query keys via `leptos-ui-routing`
- `rustok-module.toml` declares the UI surface with correct `leptos_crate` and
  `route_segment`
- The README links to this document and to the implementation guide

The structural shape taxonomy used in
[`docs/modules/registry.md`](../modules/registry.md):
`none` → `docs_boundary` → `core_only` → `core_transport` → `core_transport_ui`

---

## Related Documents

| Document | When to read |
|---|---|
| [Implementation Guide](./module-package-implementation.md) | Writing or changing code |
| [Verification Guide](./module-package-verification.md) | Checking nothing is broken |
| [FFA Definition](../research/fluid-frontend-architecture.md) | Understanding the full model |
| [Dioxus Migration Plan](../research/dioxus-ffa-ui-migration-plan.md) | Planning Dioxus work |
| [Transport Contract](./graphql-architecture.md) | Transport dual-path rules |
| [ADR: SSR-first + headless parity](../../DECISIONS/2026-04-24-ssr-first-leptos-hosts-with-headless-parity.md) | Governing decision |
| [Module UI Quickstart](../modules/UI_PACKAGES_QUICKSTART.md) | Creating a new module UI |

## Existing scaffold: draft UI preview versus live surface

The `cargo xtask scaffold` / `cargo xtask module new` generator is a long-lived
workspace entrypoint, not a new competing scaffolding system. Its native backend
now starts without invented domain state. A requested `--ui admin|storefront|dual`
without an applicable owner contract creates draft Leptos packages for later
module-owned work. They are workspace members under `future_ui` and neither
Leptos host registers them. Use `--dry-run` to inspect without writing.
The identity-only draft contains Leptos FFA files. A persisted record admin
profile also generates its own Next Admin package. The two packages share
GraphQL operation documents and English and Russian catalog entries. They
implement their UI independently. A live `provides.admin_ui` or
`provides.storefront_ui` must declare `next_package`, and the generic native
module lint verifies that the matching package exists, is imported by the
Next host module registry, and is imported by its declared route page. This
is structural package/route wiring evidence, not proof of functional parity
for data, authorization, locale, or transport behavior.

The identity-only Leptos draft keeps `core/mod.rs`, `model.rs`,
`transport/mod.rs`, `transport/native_server_adapter.rs`,
`transport/graphql_adapter.rs`, `ui/mod.rs`, and `ui/leptos/mod.rs`.
It uses the canonical `rustok-ui-transport` path selection, but both
owner-specific adapters explicitly fail with `MissingOwnerContract` until
real operations are implemented. This is **structural FFA scaffolding**, not
a working business API or a verified runtime transport. The generated shell
shows an unavailable state without simulated CRUD.
Before activation, implement actual owner operations and context-aware
native/GraphQL adapters.

The persisted admin profile (`--with-db --entity <name> --admin-resource <Resource> --ui admin`)
generates a server-paginated Leptos table, localized editor and authenticated
record operations. The editor keeps requested and effective content languages
visible and sends revisioned writes for the explicitly opened translation.
The native adapter uses `HostRuntimeContext` and trusted request extractors.
The GraphQL adapter uses the same operation documents as other headless clients.
The Next Admin package uses the host GraphQL client, Fluent catalogs and
`DataTableShell`. The scaffold installs both host bindings for `--ui admin`
and declares `admin_only`. The persisted dual profile declares `dual_surface`
and adds mounted public pages. Identity-only draft packages use `future_ui`.
The generated source places the Leptos route dispatcher, record workspace
and table binding in separate files. The manifest and the relevant source
files include commented examples for adding a sidebar page, a display column
and a typed module setting.

Blog and Product use the same [native module standard](../modules/module-authoring.md#reference-modules).
Blog illustrates the full source layout. Product's mounted catalog illustrates
the owner UI and transport boundary. Use each module's implementation plan to
check the scope of its verification.
