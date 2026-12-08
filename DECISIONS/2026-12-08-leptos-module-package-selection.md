# Select Leptos module packages at build time

- Date: 2026-12-08
- Decision status: Accepted
- Implementation status: In progress
- Extends: [Module composition is the manifest](./2026-11-12-module-composition-is-the-manifest.md)

## Decision

The deployment composition snapshot selects installed modules. Tenant enablement
is a separate runtime decision and must not change the compiled package graph.
Leptos hosts expose explicit Cargo features for removable module UI packages.
Rendering-mode features (`csr`, `hydrate`, `ssr`) configure a selected package
without selecting it. The distribution build must select the module features before
Cargo resolves dependencies; a `build.rs` registry filter alone is not removal.

Module-owned dependencies remain Cargo edges. Packages used by another selected
module or by the host remain reachable. Source files, stored tenant data and
registry entries remain untouched. This does not authorize uninstalling separately
selected platform modules when their dependent is removed. Reinstall selects the
same package features again. Next.js package composition is outside this decision.

## Cutover and verification

First expose and verify the Blog package boundary without changing the existing
standard full-profile selections. Then derive all managed server and Leptos command
features from the pinned composition snapshot and migrate the remaining hardwired
packages. The generated registry and the Cargo graph must agree for each build
mode. Verify removal and reinstall with `cargo tree` (checking direct and transitive
paths) and scoped checks with and without the module. Do not equate menu hiding
or a successful invocation of a generator with physical package exclusion.

The current admin graph also reaches the Blog backend through the AI owner
integration. The Blog UI boundary can be removed independently; it does not
justify removing a backend crate still reached by a different selected module.
