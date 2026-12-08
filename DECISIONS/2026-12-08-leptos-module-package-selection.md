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

The build plan persists explicit feature selections so executing a queued plan
cannot silently reenable Blog through Cargo or Trunk defaults. Legacy persisted
plans retain their previous defaults when these fields are missing. The interim
pilot preserves other module selections; it is not evidence that every package
can already be removed. Embedded admin assets must be generated before compiling
the server that embeds them.

The currently serving manifest must continue to match the currently serving
binary. A proposed incompatible manifest may be used for a build plan, but must
not be switched into the active runtime by bypassing serving-registry validation.
Admission, compilation and atomic release activation are different boundaries.

## Candidate requests from Leptos

The Blog Install/Uninstall commands request candidate compilation only. The
composition owner guards the base revision, canonicalizes the target, and
atomically stores the queued build and idempotent request receipt without
replacing the active state. A candidate `platform_candidate:<base revision>`
build's `manifest_revision` is the active revision observed at admission, not a
new serving revision. Its manifest snapshot and build hash identify the target.
Queued, failed, and successful compilation leave the live selection unchanged.
The deployed release must separately prove artifact identity, readiness, and a
current base revision before activation. A local executor success does not
constitute that proof. This pilot does not alter other native lifecycle commands.

## Build-input handoff

New candidate jobs bind the active base revision and canonical base manifest
hash to the canonical target manifest hash, deployment profile, and exact
execution plan. The owner checks the base inside the queue transaction; the
executor checks the target and plan before running a command. Old unbound
candidate jobs must be re-requested. A completed local build can export these
identities via `core rebuild --handoff --build_id <uuid>` without running any
command or exposing the manifest in CLI output. This handoff is an input to
release preparation, not a signed build receipt. It carries neither a deployed
artifact digest nor permission to change the active composition.
