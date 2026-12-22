---
id: doc://docs/modules/manifest.md
kind: project_overview
language: markdown
last_verified_snapshot: snap_jsonl_00000021
source_language: markdown
status: verified
---
# `modules.toml` and `rustok-module.toml` Contract

This document describes two related layers of the RusToK module contract:

- `modules.toml` at the repository root defines the composition of platform modules for a specific build.
- `rustok-module.toml` inside a path module defines the publish/runtime/UI contract of the module itself.

`modules.toml` is responsible for the composition root. `rustok-module.toml` is responsible for identity, surface wiring, UI packages and publish-ready metadata.

## Selection and availability

A preset proposes a set of modules. The resolved manifest selects a build.
Check the running registry and provider bindings against that build. Tenant
enablement, an integration setting and authorization of a particular call
remain separate checks. See [AI and Order](../../DECISIONS/2026-12-12-ai-order-status-binding.md)
and [the composition example](../architecture/overview.md#runtime-composition).

Use an optional binding when its only role is to connect selected owners.
Retired internal connector entries are rejected in active compositions. Reviewed cutover of
an existing installation preserves its tenant intent and history.
A contract or deployment profile described in the [unified plan](../research/fluid-backend-architecture-unified-plan.md#contract-first-delivery)
does not introduce a manifest key. Use only fields accepted by the parser
and the owner of the relevant extension point.

## Where Each Contract Lives

### `modules.toml`

The root manifest captures:

- List of platform modules included in the build;
- Source of each module: `path`, `git`, `crates-io`/`registry`;
- Coarse-grained dependencies through `depends_on`;
- `runtime = "module" | "extension"`: `module` is the default and is
  materialized into `ModuleRegistry`; `extension` is a catalogued capability
  contribution that is composed through the generic runtime/transport extension
  seam and must not require an application-specific registry entry;
- Platform-level settings, including `settings.default_enabled`.

This is a runtime/build-level contract for the entire platform, not for an individual crate.

### `rustok-module.toml`

The local manifest of a path module captures:

- `module.slug`, `module.name`, `module.version`, `module.description`;
- `module.ui_classification`;
- `[crate].entry_type` for the runtime module;
- Runtime entry points of the module;
- Admin/storefront UI wiring;
- Module-owned settings schema;
- Marketplace/publish metadata;
- Dependencies and conflicts related to the module itself.

For path modules from `modules.toml`, the presence of `rustok-module.toml` is mandatory.

### Dependency classification

`depends_on`, `[dependencies]`, and `RusToKModule::dependencies()` describe only
unconditional runtime requirements. A provider belongs there only when the consumer
has no valid enabled/core operating mode without it. Compile linkage, one optional
feature, one UI contribution, or a provider required by only some domain entities does
not make a lifecycle dependency.

Tenant-selected integrations use a consumer-owned typed setting and effective
capability binding. Entity- or operation-specific requirements use typed domain facts
and snapshots. For example, Blog must serve publications without Comments, and a
digital Commerce flow must not require Fulfillment merely because physical order
lines do. The former `blog -> comments` lifecycle edge has been removed; the current
`commerce -> fulfillment` manifest edge remains a cutover gap, not a pattern to copy.
Removing a lifecycle edge does not by itself remove Rust package linkage: optional
provider contracts should ultimately live behind stable owner API/port boundaries so
provider implementation crates can also be omitted from reduced builds.

The current manifest validator checks that declared static dependencies agree across
the three representations; that mechanical synchronization does not prove the edge is
semantically unconditional. The canonical classification and provider-disable rules
are in the [Settings and Configuration Architecture](../architecture/settings.md).

### Optional integration defaults

A reviewed composition can carry a boolean map in its existing `[settings]`
table. The quoted key is one literal TOML key.

```toml
[settings]
integration_defaults = { "ai.order_status" = true, "ai.blog_drafts" = true, "ai.product_catalog" = true, "ai.media_images" = false }
```

This value selects no packages and grants no permissions. Preserve it when
removing an owner. AI declares the tenant settings `order_status`,
`blog_drafts`, `product_catalog` and `media_images`, each with default `inherit`. Missing profile intent means off for inherited
requests. Explicit tenant intent still requires both effective owners and
current access. See the [Order decision](../../DECISIONS/2026-12-12-ai-order-status-binding.md) and [Blog, Product and Media decision](../../DECISIONS/2026-12-12-ai-owner-bindings.md).

### Module settings contract

`[settings]` declares the static package schema consumed by the canonical
`rustok-modules` settings owner. The declaring module owns field meaning and
runtime behavior; the server manifest adapter does not acquire those semantics.

Current executable behavior validates supported scalar/object/array shapes,
required/default values, bounds, options, and unknown keys on settings writes.
Settings are persisted in `tenant_modules.settings` and serialized with static
lifecycle writes through `module_static_tenant_lifecycle`.

The current typed nested-schema vocabulary is `properties` and `items` (plus
the simpler `object_keys` and `item_type` forms). Unknown TOML fields are not yet
rejected. In particular, existing `shape` and `additional_properties`
declarations are current drift: do not copy them as a second vocabulary. The
accepted cutover makes unknown schema keywords invalid and migrates every live
manifest to the one canonical representation.

The accepted target additionally requires exact schema digest/state, normalized
default materialization, dormant editing or atomic enable-with-settings,
active-schema validation before re-enable hooks, real predecessor/candidate
compatibility guards, Fluent presentation message IDs, and explicit
localized/sensitive metadata. These gaps and their cutover order are canonical
in the [Settings and Configuration Architecture](../architecture/settings.md).

Do not add a manifest setting without an actual owner runtime consumer. A UI
field and persisted JSON alone are decorative configuration, not implemented
behavior. New internal keys use `snake_case`; current camelCase keys are
cutover targets, not examples to copy.

The currently supported localized-value metadata is separate from UI copy:

```toml
[settings_localization]
localized_fields = { "checkout.title" = "checkout.title" }
sensitive_paths = ["provider.secret_handle"]
```

The map key is a stable owner field ID and the value is a dot-separated schema
path. Only declared string leaves without `options` may be localized; array
items have no stable identity and are rejected. A sensitive path fences that
node and all descendants. Localized values remain in parallel owner rows and
do not enter `tenant_modules.settings`. No production module currently opts in,
so this syntax is infrastructure capability rather than completed module
coverage. Labels, help, and option copy require the separate target Fluent
presentation metadata described by the settings architecture.

### `module.ui_classification`

`module.ui_classification` is mandatory for every path module and must match the actual UI wiring.

Supported values:

- `dual_surface`
- `admin_only`
- `storefront_only`
- `no_ui`
- `capability_only`
- `future_ui`

Practical rule for the current platform scope:

- A module with `[provides.admin_ui]` and `[provides.storefront_ui]` must have `dual_surface`;
- A module with only `[provides.admin_ui]` must have `admin_only`;
- A module with only `[provides.storefront_ui]` must have `storefront_only`;
- `no_ui` and `capability_only` describe headless modules and do not permit undeclared UI packages.
- `future_ui` describes an unmounted UI draft: it has no live `[provides.*_ui]` sections, but may contain Leptos `admin/` and/or `storefront/` development packages. These packages do not create routes, host registrations, or readiness evidence; `cargo xtask module lint <slug>` checks their FFA structure.
- `admin_only`, `storefront_only` and `dual_surface` describe live surfaces. Their matching Leptos packages and `[provides.*_ui]` sections must exist; the generic native lint also requires the declared Next.js package, host-module import and route-page import.
- `[provides.admin_support]` / `[provides.storefront_support]` declare reusable UI support sub-crates, not route-owning surfaces. They do not change `ui_classification`: an `admin_only` module may additionally publish a storefront support crate, and a `future_ui` module may publish support crates before it owns any surface. A directory declared as `*_support` is checked against the support-package contract, not the full FFA draft-surface contract.

### `[crate].entry_type`

If a crate implements `RusToKModule`, `rustok-module.toml` must contain
`[crate].entry_type` matching the actual runtime entry type. Enrolled canonical native
modules place the implementation in `src/module.rs` and deliberately re-export the
entry type from the thin `src/lib.rs` facade; historical modules may still implement it
in `src/lib.rs` until their bounded layout cutover.

Practical rule:

- `pub struct BlogModule;` + `impl RusToKModule for BlogModule` require `entry_type = "BlogModule"`;
- A capability crate without `RusToKModule` may omit `entry_type`.

An `extension` entry in `modules.toml` is intentionally not a
`ModuleRegistry` entry. It may still own GraphQL/native transport and module
UI declarations in `rustok-module.toml`. The host receives it through the
generic contribution mechanism; adding a capability-specific import or feature
to `apps/server` is not a substitute for that mechanism.

### Synchronization of Runtime Metadata

If a crate implements `RusToKModule`, the values of `module.slug`, `module.name` and
`module.description` in `rustok-module.toml` must match `slug()`, `name()` and
`description()` in its canonical runtime implementation source (`src/module.rs` for
the enrolled layout, otherwise `src/lib.rs`).

### `provides.graphql` and `provides.http`

If `rustok-module.toml` declares:

- `[provides.graphql].query`
- `[provides.graphql].mutation`
- `[provides.http].routes`
- `[provides.http].axum_router`
- `[provides.http].webhook_routes`

then the corresponding type/function symbols must actually exist inside `src/**/*.rs`
of the module. The manifest must not reference decorative or already removed transport surfaces.

`routes` is not a live manifest field and must not be declared by a live module.
`axum_router` is the active entrypoint: it names a function that accepts
`&rustok_api::HostRuntimeContext` and returns the module-owned `axum::Router`
(or a fallible result containing one). The host code generator mounts that
entrypoint directly; there is no parallel routing model.

### `provides.cli`

`[provides.cli]` is optional metadata for module-local operational command
adapters. It does not make the module domain crate depend on CLI parsing or
terminal concerns. The provider implementation must live in a module-local
`cli/` adapter package or external integration package, and it must implement
`rustok-cli-core` command/provider contracts.

Supported keys:

- `namespace`: optional command namespace; defaults to the module slug and must
  use `snake_case`.
- `factory`: Rust path to a function returning `Box<dyn CommandProvider>`.
- `provider`: Rust path to a provider type that implements `Default` and
  `CommandProvider`; the generated registry wraps it with `Box::new(...)`.

Declare exactly one of `factory` or `provider`. The selected distribution
registry is generated from this metadata into `rustok-cli-registry`; it is not
hand-maintained inside `rustok-cli`.

### Native install and uninstall dependency preview

In both admin clients, `moduleDependencyPreview` is read-only and requires
the same operator privileges as the corresponding mutation. Install follows
required dependencies transitively and names the missing modules before
confirmation. Uninstall lists blocking dependents and retained dependencies. Installation or removal does not rewrite tenant activation
overrides or publish data. When ordinary dependencies do not block the request,
preview also runs the exact write-side validation on a copy, including deployment
co-requisites and compiled-registry constraints. Preview never promises that a
crate will vanish from every compiled role: another role or crate can still use
it. It does not cascade ordinary module removal or purge data. Confirmation
uses the exact preview revision, and the write rechecks it.

The shared native build selector also retains explicitly selected opt-in
modules such as Digital Keys. Those features are not Cargo defaults; selecting
one for the reviewed build does not grant live install or tenant activation.

The tenant admin list projects only native modules selected by the serving
composition and present in the compiled registry, before applying its row
limit. Retained overrides for absent modules are dormant: the list does not
expose them, a direct settings lookup returns not found, and neither read
deletes or rewrites their settings or lifecycle revision. After a later
composition restores the module, its retained override is visible again.

## Mandatory Minimum for a Path Module

Every path module from `modules.toml` must have:

- `Cargo.toml`;
- Root `README.md` in English;
- `docs/README.md` in English;
- `docs/implementation-plan.md` in English;
- `rustok-module.toml`.

The root `README.md` is considered part of the acceptance contract and must contain:

- `## Purpose`
- `## Responsibilities`
- `## Entry points`
- `## Interactions`
- A link to the local `docs/README.md`

Local docs are needed even for modules without admin/storefront UI.

### Minimum Documentation Contract

For a path module, the documentation contract is considered closed only if both layers are satisfied:

- Root `README.md` in English with sections `Purpose`, `Responsibilities`, `Entry points`, `Interactions` and a link to `docs/README.md`;
- Local `docs/README.md` in English as the live runtime/module contract;
- Local `docs/implementation-plan.md` in English as the live plan for bringing the module to its target state.

Minimum skeleton of local `docs/README.md`:

- `## Purpose`
- `## Responsibility Zone`
- `## Integration`
- `## Verification`
- `## Related Documents`

Minimum skeleton of local `docs/implementation-plan.md`:

- `## Scope`
- `## Current State`
- `## Milestones`
- `## Verification`
- `## Update Rules`

Additional sections are allowed, but this minimum must be preserved.

## What `cargo xtask module validate` Checks

`cargo xtask module validate <slug>` works only for slugs from `modules.toml` and validates the actual scoped contract:

`cargo xtask module validate` without slug iterates all local `source = "path"` modules from `modules.toml`. This is not auto-discovery by `crates/`: a new crate becomes a platform module only after being added to `[modules]`.

- Slug exists in `modules.toml`;
- For `source = "path"`, `path` is specified;
- `rustok-module.toml` exists at the expected path;
- `module.slug` matches the slug from `modules.toml`;
- `module.version` in `rustok-module.toml` matches the version from `Cargo.toml`;
- `module.ui_classification` exists, uses a supported value and is consistent with the manifest's live `[provides.*_ui]` declarations; physical Leptos package structure and Next.js package/route wiring are checked separately by `cargo xtask module lint <slug>`;
- If a crate implements `RusToKModule`, `[crate].entry_type` exists and matches the runtime entry type;
- If a crate implements `RusToKModule`, `module.slug`, `module.name` and `module.description` match its canonical runtime implementation source;
- If a module is marked as `required = true` in `modules.toml`, the runtime type explicitly returns `ModuleKind::Core`; an optional module does not declare `ModuleKind::Core`;
- If a crate implements `RusToKModule`, its `permissions()` contains no duplicates, uses only existing `Permission::*` constants or valid `Resource::*/Action::*` pairs from `rustok-core`, and covers the minimum runtime RBAC surface where this minimum is already fixed by platform contracts;
- For modules whose event-driven behavior has already been moved to a module-owned runtime path (`index`, `search`, `workflow`), `src/lib.rs` publishes listeners through `register_event_listeners(...)`, rather than falling back to hidden host-owned wiring;
- For `workflow`, webhook ingress remains a module-owned surface: the module holds `controllers::webhook_routes()`, and `apps/server` only re-exports it through a shim; the cron path is not mixed with webhook/event listener wiring;
- Preserve `index != search`. Index owns structured planning and optional materialized reads. Search owns ranked discovery, `search_documents`, audience checks, diagnostics and independent refresh through Events.
- `search` holds the operator-plane contract as part of the module surface: `SearchDiagnosticsService`, `SearchAnalyticsService`, `SearchSettingsService`, `SearchDictionaryService`, documented control-plane markers in `README.md` and local `docs/observability-runbook.md` are not considered optional noise and must not be lost during refactoring;
- If `[provides.graphql]` or `[provides.http]` are declared, the corresponding symbols actually exist in the module code; `provides.http.routes` and `provides.http.axum_router` are mutually exclusive;
- If a server shim exists for a module in `apps/server/src/controllers/<slug>/`, it exports `pub routes()` and/or `pub webhook_routes()` for all declared HTTP surfaces;
- `package.license` resolves through `Cargo.toml` or workspace inheritance;
- `module.description` is sufficient for publish readiness;
- `depends_on` from `modules.toml`, `[dependencies]` in `rustok-module.toml` and `RusToKModule::dependencies()` do not diverge;
- An optional module has a `mod-<slug>` feature in `apps/server/Cargo.toml`, this feature resolves to a real `ModuleRegistry` entry, and its `mod-*` dependencies match `depends_on` from `modules.toml`;
- For a `capability_only` ghost module, an always-linked server dependency path is acceptable: `mod-<slug>` may be an empty feature-guard for registry/codegen wiring if the crate itself is already connected to `apps/server` as a shared capability dependency;
- A `required = true` module is registered directly in `apps/server/src/modules/mod.rs`, and an optional module does not bypass feature/codegen wiring;
- `settings.default_enabled` lists only optional modules; required/core modules are not included there and are considered always active;
- `settings.default_enabled` forms a dependency-closed optional graph: if an optional module is enabled by default, its optional dependencies are also present in `default_enabled`;
- Each slug from `settings.default_enabled` is present in the default feature-set of the server as `mod-<slug>`;
- Root `README.md`, `docs/README.md` and `docs/implementation-plan.md` are present and match the minimum format;
- Wiring for `admin/` and `storefront/` is consistent with `[provides.admin_ui]` and `[provides.storefront_ui]`;
- If a UI sub-crate is declared in the manifest, its `Cargo.toml` actually exists and the version matches the main module version.
- `[provides.admin_ui]` requires not only `leptos_crate`, but also non-empty `route_segment`, `nav_label` and `[provides.admin_ui.i18n]` with `default_locale`, `supported_locales`, `leptos_locales_path`.
- An optional `nav_label_key` selects a module Fluent message for the Leptos root label or a child page via the package’s `translate_ui` export. The static `nav_label` supplies the fallback.
- `[provides.admin_ui].nav_group` and `nav_order` are optional navigation metadata for the host sidebar. If not specified, `apps/admin` uses standard groups `Content`, `Commerce`, `Runtime`, `Governance`, `Automation`, `Other`.
- `[provides.admin_ui].nav_permissions_any` optionally declares the effective
  permission keys that admit the Leptos menu entry instead of the default
  administrator role. Empty lists or invalid keys hide the entry. The owner
  must also be enabled for the tenant. This is a navigation hint; the module
  route and transport still enforce their own authorization.
- `[[provides.admin_ui.shell_links]]` declares links to an already mounted
  Leptos route outside the generated module page tree. Each entry specifies
  `section` (`management` for administrators or `account` for signed-in
  users), a unique internal `href`, an `icon`, a fallback `label`, and its
  module-local `label_key`. The package exports `translate_ui` for that key.
  Optional `detail_label_key` supplies a second breadcrumb for descendants.
  The shell reads these links only for effectively enabled modules. The
  declaration does not mount a route or grant permission. Use
  `child_pages` for normal `/modules/<segment>` pages.
- `[[provides.admin_ui.child_pages]]` is canonical metadata for nested admin navigation: each item declares `subpath`, `title`, `nav_label` and is mounted under `/modules/:route_segment/:subpath`.
- `provides.admin_ui.protected_document_subpath` optionally opts exactly one declared child page into the embedded Admin protected-document profile. The Leptos package must export `read_admin_document` (the `rustok_ui_core::admin_document::UiAdminDocumentRead` contract), reading its existing native owner projection. No other module page is opted in; the host checks direct Auth, effective Modules policy and exact owner projection before reusing HTML. The current profile accepts the exact child URL without a query string; other documents use fresh client mounting.
- `[[provides.admin_ui.components]]` with `slot = "nav_item"` registers an
  additional no-prop sidebar component exported by the module's Leptos UI
  crate. The shell applies the effective availability of the declaring
  module before invoking it. Use the standard page and child-page
  descriptors for ordinary navigation links instead of duplicating them in
  the slot.
- The presence of `[settings]` in `rustok-module.toml` does not create a module-owned settings page. The host shows a contextual settings link at `/modules?module_slug=<slug>` and uses the existing tenant settings editor.
- `[provides.storefront_ui]` requires not only `leptos_crate`, but also non-empty `slot`, `route_segment`, `page_title` and `[provides.storefront_ui.i18n]` with `default_locale`, `supported_locales`, `leptos_locales_path`. The `slot` value must be one of the platform-known slots: `header_navigation`, `home_after_hero`, `home_after_catalog`, `home_before_footer`, `footer_navigation`, `checkout_shipping_handoff`, `checkout_payment_handoff`, `checkout_result_handoff`.
- A surface sub-crate exports its root page component under the codegen convention name: `apps/storefront` mounts `{PascalCase(slug)}View` (for example `BlogView`) and `apps/admin` mounts `{PascalCase(slug)}Admin` (for example `BlogAdmin`). Host build scripts generate these references from the manifest slug; a differently named root component does not resolve.
- `[[provides.storefront_ui.components]]` declares additional no-prop Leptos contributions from the same module UI crate. Each item requires a unique `id`, exported Rust `component`, platform-known `slot`, and may set deterministic `order`. The host registers these through the generic storefront registry; host source must not import module-specific layout components directly.
- `[provides.admin_support]` / `[provides.storefront_support]` declare that the `admin/` or `storefront/` sub-crate is a support crate instead of a surface: it publishes reusable (typically prop-driven) Leptos components that other modules' surfaces or hand-written host compositions embed. The section requires a non-empty `leptos_crate`; `[provides.*_support.i18n]` is optional and, when present, follows the same contract as surface i18n. A support crate owns no route, slot, or navigation entry and is not registered by host codegen. Declaring both the surface section and the support section for the same host is an error: the single sub-crate is either a surface or a support crate.
- If a UI sub-crate is declared in the manifest, the corresponding host (`apps/admin` or `apps/storefront`) actually connects it as a dependency and forwards mandatory host feature links (`/hydrate`, `/ssr`) where the sub-crate exports them.
- The host dependency on a UI sub-crate points to the canonical module path (`crates/modules/<module>/admin` or `crates/modules/<module>/storefront`), not to an arbitrary compatible crate with the same name.
- If a module publishes `admin_ui` or `storefront_ui`, the host composition includes UI surfaces of its direct module dependencies for the same surface when those dependencies also publish such UI.
- `apps/admin` and `apps/storefront` do not contain orphaned first-party UI dependencies: a path dependency on `crates/modules/*/admin` or `crates/modules/*/storefront` is allowed only if the corresponding `rustok-module.toml` actually declares this crate as `admin_ui`/`storefront_ui` (surface) or `admin_support`/`storefront_support` (support crate composed by hand-written host code). The same rule applies to module UI packages: a module surface may depend on another module's storefront/admin sub-crate only when that sub-crate is declared as a support crate (or as the surface of a declared module dependency whose UI the host composes).
- `apps/admin` and `apps/storefront` do not contain orphaned host feature entries: `hydrate`/`ssr` do not reference `crate/feature` for a first-party module UI crate if that crate is no longer declared in the module manifest or is no longer connected as a host dependency.
- Central navigation does not lag behind manifest wiring: `docs/modules/_index.md` contains docs/plan links of the module, and `docs/modules/UI_PACKAGES_INDEX.md` lists declared admin/storefront UI surfaces.

If a slug is missing from `modules.toml`, `xtask` returns `Unknown module slug`.

## What `cargo xtask validate-manifest` Checks

`cargo xtask validate-manifest` checks the central composition contract:

- `modules.toml` parses and uses a supported schema version;
- `default_enabled` references only actually declared modules;
- `does not contain missing slugs;
- `source` specification is valid for each module;
- `apps/server` holds the module-owned event runtime path through the shared `module_event_dispatcher`;
- All path modules actually contain `rustok-module.toml`.

This step does not replace `cargo xtask module validate <slug>`, but complements it.

Description of the workspace tool itself, its responsibilities and operator entrypoints lives in [`xtask/README.md`](../../xtask/README.md).

## Build-time Manifest Compiler Assessment

The current production baseline leaves `modules.toml`, `rustok-module.toml`, `cargo xtask validate-manifest` and scoped
`cargo xtask module validate <slug>` as the canonical manifest validation path. A separate build-time manifest compiler is not yet
introduced as a release blocker.

Reasons:

- Runtime composition already has two validation levels: general composition contract and scoped module contract;
- Production runtime stores immutable manifest snapshot/hash in `platform_state`, so the active module composition does not depend
  on ad-hoc auto-discovery by workspace;
- A compiler before extracting a shared foundation boundary will strengthen coupling between `apps/server`, `xtask` and registry/bootstrap
  validation, because it will start generating host wiring before ownership boundary stabilization;
- Current guardrails require explicit optional module wiring through `mod-<slug>` features and registry entry, which better
  corresponds to a controlled rollout.

Recommended order for decoupling manifest processing:

1. Extract a shared foundation contract for reading and normalizing `modules.toml`/`rustok-module.toml`. (Completed: `crates/libs/rustok-manifest`).
2. Move shared DTOs, canonical hash and pure validation rules there without dependency on server runtime. (Completed: `rustok-manifest`).
3. Leave `apps/server` as the owner of runtime wiring, and `xtask` as the owner of preflight/CI validation. (Completed: `apps/server/build.rs` and `xtask` consume `rustok-manifest`).
4. Only after that consider a build-time compiler as a thin generator over the foundation package.

The foundation layer is now canonical in `crates/libs/rustok-manifest`. It provides zero-dependency parsing, validation, and deterministic BTreeMap serialization for both build scripts and CLI tools. `rustok-api::module_registry_contract` owns runtime comparison of manifest snapshot and registry state.

## Minimal `modules.toml` Example

```toml
schema = 2
app = "rustok-server"

[modules]
blog = { crate = "rustok-blog", source = "path", path = "crates/modules/rustok-blog", depends_on = ["content"] }
content = { crate = "rustok-content", source = "path", path = "crates/modules/rustok-content" }

[settings]
default_enabled = ["content", "blog"]
```

## Minimal `rustok-module.toml` Example

```toml
[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
description = "Blog module with admin and storefront surfaces."
ownership = "first_party"
trust_level = "verified"

[crate]
entry_type = "BlogModule"

[provides.graphql]
query = "graphql::BlogQuery"
mutation = "graphql::BlogMutation"

[provides.http]
routes = "controllers::routes"

[provides.cli]
namespace = "blog"
factory = "rustok_blog_cli::command_provider"

[provides.admin_ui]
leptos_crate = "rustok-blog-admin"
route_segment = "blog"
nav_label = "Blog"
nav_group = "Content"
nav_order = 20

[[provides.admin_ui.child_pages]]
subpath = "posts"
title = "All Blog Posts"
nav_label = "All Posts"

[[provides.admin_ui.child_pages]]
subpath = "new"
title = "Add Blog Post"
nav_label = "Add Post"

[provides.storefront_ui]
leptos_crate = "rustok-blog-storefront"
route_segment = "blog"
page_title = "Blog"
slot = "home_after_catalog"

[marketplace]
category = "content"
publisher = "rustok"
tags = ["blog", "editorial"]
description = "Blog module with admin and storefront surfaces."
```

## UI Sub-crate Invariants

- The presence of `admin/Cargo.toml` without `[provides.admin_ui].leptos_crate` or `[provides.admin_support].leptos_crate` is considered a wiring error.
- The presence of `storefront/Cargo.toml` without `[provides.storefront_ui].leptos_crate` or `[provides.storefront_support].leptos_crate` is considered a wiring error.
- Declaring `[provides.admin_ui].leptos_crate` or `[provides.admin_support].leptos_crate` without an actual `admin/Cargo.toml` is considered an error.
- Declaring `[provides.storefront_ui].leptos_crate` or `[provides.storefront_support].leptos_crate` without an actual `storefront/Cargo.toml` is considered an error.
- Declaring both the surface section and the support section for the same host (`admin_ui` + `admin_support`, or `storefront_ui` + `storefront_support`) is considered an error.
- Versions of UI sub-crates must match the version of the main module.

The mere presence of an `admin/` or `storefront/` subfolder is not considered proof of integration. The canonical source of truth here is manifest wiring.

## UI Support Sub-crates

Some modules publish Leptos components that are rendered inside other modules' surfaces or inside hand-written host compositions, typically because the component is prop-driven (bound to a concrete subject entity) and therefore cannot be a no-prop registry/slot contribution. Such a sub-crate is declared as a support crate:

```toml
[provides.storefront_support]
leptos_crate = "rustok-reactions-storefront"

[provides.storefront_support.i18n]
default_locale = "en"
supported_locales = ["en", "ru"]
leptos_locales_path = "storefront/locales"
```

Live examples: `rustok-comments` publishes `rustok-comments-storefront-support` (embedded by `rustok-blog` storefront surfaces) while remaining `admin_only`; `rustok-reactions` publishes `rustok-reactions-storefront` (the `ReactionBar` component composed by the storefront host into forum pages) while remaining `future_ui`. A support crate is bundled and version-checked like a surface sub-crate in publish artifacts (under its own `ui_packages` key), but hosts never generate routes, slots, or navigation entries for it.

## Support and Capability Crates

Not every crate in the workspace is a platform module.

- Platform modules live in `modules.toml` and pass scoped validation through `cargo xtask module validate <slug>`.
- Foundation/shared/support/capability crates may have local docs and their own contracts, but are not required to have a slug in `modules.toml`.
- If a capability crate needs a formal runtime/module contract, it can be registered in `modules.toml` as a `capability_only` ghost module. Current live examples of this pattern: `alloy` and `flex`.

For such crates, the documentation minimum still applies:

- Root `README.md`;
- `docs/README.md` if needed;
- `docs/implementation-plan.md` if needed.

If a support/capability crate already publishes local docs, it is recommended to follow the same structural standard as platform modules: English root `README.md`, English `docs/README.md`, English `docs/implementation-plan.md`.

But they do not pass `module validate` until they become a platform module.

## How to Add a New Platform Module

`xtask` learns about a new platform module only from `modules.toml`. The presence of a crate in `crates/` alone does not make it a module.

Minimum order of addition:

1. Create a crate, typically `crates/modules/rustok-<slug>/`, and ensure it is part of the Cargo workspace.
2. Add mandatory local documents: root `README.md`, `docs/README.md`, `docs/implementation-plan.md`.
3. Add `rustok-module.toml` with correct `module.slug`, `module.version`, `module.ui_classification`, dependency metadata and `[crate].entry_type` if the crate implements `RusToKModule`.
4. Add the slug to `[modules]` inside `modules.toml`; use `required = true` only for core modules, leave all other modules as optional.
5. Synchronize dependencies in three places: `modules.toml.depends_on`, `[dependencies]` in `rustok-module.toml`, `RusToKModule::dependencies()`.
6. For an optional runtime module, add a `mod-<slug>` feature and server wiring in `apps/server/Cargo.toml`.
   For a regular optional module this means `dep:<crate>`, and for a `capability_only` ghost module an empty feature-guard is acceptable if the crate is already always-linked as a shared server capability dependency.
7. For a required runtime module, add direct registration in `apps/server/src/modules/mod.rs`.
8. For module-owned UI, declare `[provides.admin_ui]` and/or `[provides.storefront_ui]` only together with an actual UI sub-crate and host wiring. If the sub-crate only publishes reusable components for composition into other surfaces, declare `[provides.admin_support]` / `[provides.storefront_support]` instead (see "UI Support Sub-crates").
9. Update navigation: `docs/modules/_index.md`, `docs/modules/registry.md`, and for UI modules also `docs/modules/UI_PACKAGES_INDEX.md`.
10. Run local preflight: `cargo xtask validate-manifest`, `cargo xtask module validate <slug>`, `cargo xtask module test <slug>`.

The file template and minimum sections live in the [module documentation template](../templates/module_contract.md).

## Recommended Local Preflight

For a path module before publication or significant development, use:

```powershell
cargo xtask module validate blog
cargo xtask module test blog
```

If the entire platform composition contract changes, add:

```powershell
cargo xtask validate-manifest
```

## Related Documents

- [How to Write a Module in RusToK](./module-authoring.md)
- [Module and Application Registry](./registry.md)
- [Module Platform Crate Registry](./crates-registry.md)
- [Module Documentation Index](./_index.md)
- [Module Documentation Template](../templates/module_contract.md)
- [Main Verification README](../verification/README.md)

> Document status: current. When changing `xtask` rules, the acceptance contract for modules or the platform module composition, update this file together with `docs/index.md`.

## Runtime Snapshot and Manifest Hash

`modules.toml` remains a declarative bootstrap/dev manifest, but production runtime reads the active composition from
`platform_state`. During install/uninstall/upgrade, the control plane stores the full manifest JSON snapshot and SHA-256 hash
of this snapshot. The hash is computed from the canonical JSON of the entire manifest, not just the module list, so changes
to `settings`, build profile, source pins and dependency metadata change the immutable artifact identity.
