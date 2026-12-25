# `rustok-manifest` Contract and Architecture

## Purpose

`rustok-manifest` is the canonical owner of declarative manifest modeling, deserialization, and pure contract verification for RusToK. It prevents semantic drift between compile-time codegen (`build.rs`), preflight CLI validation (`xtask`), and host runtime validation.

## Responsibility Zone

- **Canonical models**: Types corresponding exactly to `modules.toml` schema version 2 and `rustok-module.toml`.
- **Pure validation**: Deterministic in-memory checks for slugs, UI classifications, and topological acyclicity of `depends_on`.
- **Deterministic snapshot**: SHA-256 state hashing with BTreeMap-sorted key ordering.
- **Dependency isolation**: Zero database, async-runtime, or HTTP framework dependencies.

## Native feature selection

The shared policy distinguishes backend-only Tax from independently selectable
Leptos Blog, Forum and Forms. Candidate and release preflight follow
package-local Cargo aliases and reject effective modules absent from the
reviewed manifest. In the opposite direction a reviewed installed module
with an explicit `mod-*` Cargo feature must be present in the expanded
composition, not silently omitted. Scaffolding records a new native
feature under `native-composition-opt-ins` rather than Cargo defaults.
The explicit `admin-hydrate` and `server-hydrate` release selectors
require an embedded Leptos Admin in the same snapshot; ordinary
`admin` and `server` modes retain their current build selections.
Media and Profiles default on for ordinary Cargo builds
but follow reviewed manifest membership for explicit native builds. This does
not admit live module membership changes. Physical dependency isolation
requires actual builds.

The release selector materializes package contracts from the checkout used
to build the selector. [Deployment selection](../src/deployment.rs) checks
package identities, exact version pins, ordinary dependency declarations and
deployment co-requisite membership/version ranges before returning features.
It does not add co-requisites to the dependency order or enable tenant
modules. Missing or unmaterialized package evidence is a refusal, not proof
of no requirements. The pure validator accepts package facts from callers;
it does not perform source discovery or verify a running release.

## Integration

- Used by `apps/server/build.rs` to eliminate custom TOML structs.
- Used by `xtask` to replace local `manifest_io.rs` models.
- Integrated via Cargo workspace dependencies: `rustok-manifest = { path = "crates/libs/rustok-manifest" }`.

## Verification

- Pure Rust unit tests in `crates/libs/rustok-manifest/tests/manifest_tests.rs`.
- Scoped compilation verification: `cargo check -p rustok-manifest`.
- Integration tests parsing the live repository manifests: `cargo test -p rustok-manifest`.

## Related Documents

- [Implementation plan](./implementation-plan.md)
- [Crate README](../README.md)
- [Manifest-Layer Contracts](../../../../docs/modules/manifest.md)
- [Architecture Quick Reference](../../../../ARCHITECTURE.md)
- [ADR: Shared Platform Manifest Foundation Library](../../../../DECISIONS/2026-10-15-rustok-manifest-foundation-library.md)
