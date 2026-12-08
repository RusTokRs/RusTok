---
id: doc://docs/UI/module-package-verification.md
kind: project_overview
language: markdown
status: active
---

# Module UI Package Verification Guide

Run these checks after any change to a Leptos UI package, host app wiring, or i18n files.

For the code rules being verified, see
[Implementation Guide](./module-package-implementation.md).
For the architectural context, see
[Architecture Guide](./module-package-architecture.md).

---

## Module-owned navigation inventory

A UI audit must distinguish registering and rendering. The owner package
defines links and screens. Hosts may mount routes, inject request context,
compose multiple owners, and render their registered links. A successful
registration is not browser or transport-parity evidence.

The 2026-12-08 source pass compared the selected `modules.toml` manifests,
the four host registries, the Next.js package entrypoints, and the remaining
host-local feature and route adapters. The structural verifier covered
all 65 selected native path modules, comparing before-and-after findings.
The broad verifier still reports pre-existing layout and parity findings;
this pass introduces no additional diagnostics.

| Surface | Boundary and work still open |
| --- | --- |
| Leptos Admin | Manifest-owned native pages use the generated registry. Email settings now register from Email; RBAC declares its permission audience without a host exception; Auth owns the identity and account links and labels even though the routes mount in the host; Events mounts the Iggy-owned component under its own lifecycle. MCP registers its owner sidebar link and guards the direct route using effective `mcp:manage`, not a tenant-module slug. |
| Next.js Admin | Module groups are registered by packages and filtered by effective slug; package presence alone does not imply a route or link. Auth now owns its login, account, user and OAuth workspaces and links; the host keeps session infrastructure. Brand, Bundles and Relations own independent packages, guarded routes and sidebar entries; Product composes only enabled owner surfaces in its editor. MCP registers a capability-gated menu item and uses the same owner access decision for its direct route. The missing Next surfaces for Leptos-only modules are not certified by this pass. |
| Leptos storefront | The generated registry mounts declared pages and slots. Comments and Reactions are support packages, so they do not add standalone menu entries; their consuming surfaces own the composition. Host header, locale and checkout composition are not independent module UI. |
| Next.js storefront | Registered storefront sections are filtered by module availability; route-only packages need not add a menu entry. Search registers its own home-slot identity and accepts the host's cross-owner Search/Product composition. Brand, Pricing and Product also have host route adapters; inspect their responsibilities before moving transport or cross-owner orchestration into a package. |

Verify a completed owner migration through both hosts where a counterpart is
advertised: enabled and authorized, disabled, denied, and switched tenant.
For a headless or support-only module, verify that no standalone menu item is
created. A package discovered in the source tree is not evidence that its
route is mounted in the deployed composition.

### Module navigation regression

- Next.js: `npm --prefix apps/next-admin run test:e2e:module-navigation`
  exercises the actual admin shell in Chromium against a loopback fixture with
  more than 100 enabled modules. Brand
  must disappear from the sidebar and reject its direct route after a disabled
  policy is observed, then reappear when re-enabled. MCP shows and mounts its
  workspace only when the separate management capability is granted. Denied
  routes must not fetch owner data. The test uses a loopback IP to guard against
  Next.js rewriting it to localhost before the gateway origin check.
- Leptos: `cargo test -p rustok-admin --lib brand_navigation_and_direct_route_follow_the_same_owner_policy`
  checks the manifest-generated Brands link and route against the same effective
  policy. This is registry coverage, not an authenticated browser run.
- Leptos navigation transport: `cargo test -p rustok-admin --lib navigation_tests`
  checks complete paged slug sets and rejects truncated, duplicated or changed
  snapshots. An authenticated user without module-registry privileges can load
  normal navigation; the registry itself remains separately authorized.
- On a disposable Leptos deployment, verify the shell as a user with
  `users:read` but no `modules:read`, `modules:list`, or `modules:manage`.
  The RBAC workspace remains visible and the module registry's protected read
  still fails. Check an enabled module's direct route and then the same route
  after its availability is changed by a separate authorized operator.

Deploy the GraphQL server with `moduleNavigation` before updating either
GraphQL-based admin host. The public, capped `enabledModules` query is unchanged;
it is not used to reconstruct admin menu availability.


## Minimum Checks for Any Module UI Change

Run in this order:

```powershell
# 1. Check native/FFA architecture and live Next.js package/route wiring
cargo xtask module lint <slug>

# 2. Validate module manifest and publish metadata
cargo xtask module validate <slug>

# 3. Run module-scoped tests
cargo xtask module test <slug>
```

Replace `<slug>` with the module slug from `rustok-module.toml`, e.g. `blog`, `pages`,
`product`, `forum`, `search`, `commerce`, `cart`, `pricing`, `region`, `workflow`.

---

## After i18n / Locale File Changes

```powershell
# Verify locale key parity between Leptos and Next.js stacks
npm run verify:i18n:ui

# Verify locale contract wiring (manifest declarations, bundle loading)
npm run verify:i18n:contract
```

Run both when:
- Adding or renaming keys in `admin/locales/*.json` or `storefront/locales/*.json`
- Adding a new locale file
- Changing `[provides.admin_ui.i18n]` in `rustok-module.toml`

---

## After Host App Wiring Changes (`apps/admin`, `apps/storefront`)

```powershell
# Verify FFA host contract (navigation policy in core.rs, render in leptos adapter)
npm run verify:frontend:host-ffa-contract

# Verify storefront module route contract
npm.cmd run verify:storefront:routes
```

Run when:
- Adding or changing a mounted module surface in host `build.rs`
- Modifying `src/widgets/app_shell/` or `src/widgets/header/`
- Adding host-level route segments

---

## Architecture Guard (FFA Structure)

Checks that `core.rs` / `core/` contain no `leptos::*` imports, that UI adapters do not
call raw transport internals, and other structural rules.

```powershell
# On Windows
powershell -ExecutionPolicy Bypass -File scripts/verify/verify-architecture.ps1

# FFA migration guardrails batch (if the module is part of the rollout)
npm run test:verify:ffa:ui:migration
```

Run when:
- Adding new files to `core.rs`, `core/`, or `ui/leptos.rs`
- Touching `transport/` boundaries
- Adding new dependencies to a module UI crate

---

## Shared Auth Client Boundary (for `rustok-auth-ui`)

```powershell
npm run verify:auth:ui-boundary
npm run test:verify:auth:ui-boundary
cargo test --locked -p rustok-auth-ui --lib
cargo test --locked -p rustok-auth-ui --lib --features ssr
cargo test --locked -p rustok-auth-ui --test shared_client_contract
cargo test --locked -p rustok-auth-ui --test shared_client_contract --features ssr
```

Also check CSR and hydrate WASM and both real hosts; the source/metadata guard
is not evidence of cookie, browser-provider, or service behavior.

---

## Auth Admin Boundary (for `rustok-auth-admin`)

```powershell
npm run verify:auth:admin-boundary
```

---

## Forum Storefront Boundary (for `rustok-forum-storefront`)

```powershell
npm run verify:forum:storefront-boundary
```

---

## Full Pre-Commit Sequence for Module UI Work

```powershell
cargo xtask module validate <slug>
cargo xtask module test <slug>
npm run verify:i18n:ui
npm run verify:i18n:contract
npm run verify:frontend:host-ffa-contract
powershell -ExecutionPolicy Bypass -File scripts/verify/verify-architecture.ps1
```

---

## What Each Check Catches

| Check | Catches |
|---|---|
| `module lint <slug>` | Native/FFA source layout, dependency boundaries, private entities, adapter wiring, and structural Next.js package/route imports |
| `module validate <slug>` | Manifest identity, declared UI metadata, local docs and publish metadata |
| `module test <slug>` | Broken transport adapters, failed unit/integration tests |
| `verify:i18n:ui` | Key drift between `admin/locales/` and `apps/next-admin/messages/` |
| `verify:i18n:contract` | Undeclared locale bundles, missing manifest wiring |
| `verify:frontend:host-ffa-contract` | Navigation/header policy leaking into Leptos render adapter |
| `verify:storefront:routes` | Broken or missing storefront module route segments |
| `verify-architecture.ps1` | `leptos::*` in `core`, UI calling raw transport internals |
| `test:verify:ffa:ui:migration` | FFA structural shape regressions across all rollout modules |

---

## Common Errors and Fixes

**`leptos` dependency found in core module`**
— Remove `use leptos::*` or `use leptos_router::*` from `core.rs`. Move the offending
logic to `ui/leptos.rs` or extract a transport-neutral type into `model.rs`.

**`i18n key not found in messages/<lang>.json`**
— Add the missing key to both `admin/locales/en.json` and `apps/next-admin/messages/en.json`
(and `ru.json`). Keys must be nested identically in both files.

**`ui adapter calls graphql_adapter directly`**
— Replace the direct call with a call to the facade in `transport/mod.rs`. The UI layer
must not know which adapter was selected.

**`module manifest declares leptos_crate but admin/Cargo.toml not found`**
— Either create `admin/Cargo.toml` with the matching crate name and version, or remove
`[provides.admin_ui]` from `rustok-module.toml` if the UI is not ready yet.

**CSR build fails with `server function not available`**
— A `#[server]` call is being made in the CSR/headless profile instead of the GraphQL selected path. Wrap
the native call in `#[cfg(feature = "ssr")]` and implement `graphql_adapter.rs` for the
same operation.

---

## Related Documents

| Document | Purpose |
|---|---|
| [Architecture Guide](./module-package-architecture.md) | Why the structure is this way |
| [Implementation Guide](./module-package-implementation.md) | Code rules and patterns |
| [FFA Migration Plan](../research/dioxus-ffa-ui-migration-plan.md) | Phase-gate criteria |
| [FFA Parity Checklist](../verification/ffa-ui-parity-checklist.md) | Phase-gate evidence tracker |
| [Module UI Quickstart](../modules/UI_PACKAGES_QUICKSTART.md) | Step-by-step for new packages |

## Draft scaffolding UI preview

The existing generator creates unmounted Leptos FFA development packages;
add `--dry-run` to preview the file set without writing:

```bash
cargo xtask scaffold example --ui dual
cargo xtask scaffold example --ui dual --dry-run
```

The generated crates are **unmounted development skeletons**; no UI
surface is registered and no business operation is implemented. The Leptos FFA preview includes real
native/GraphQL selection wiring, but each owner adapter returns a typed
missing-owner error. Neither adapter performs a business operation.
Classic Next.js packages belong to their hosts and are not generated here.
Do not claim runtime readiness. Template structure is checked by the
unit tests in `xtask/src/scaffold/ui.rs`. Production UI verification
requires real owner contracts and the commands earlier in this guide.
