# Implementation Plan: `rustok-manifest` Foundation Extraction

## Scope

Extract shared manifest DTOs, pure validators, and snapshot hashing into `crates/libs/rustok-manifest`, unifying `modules.toml` and `rustok-module.toml` processing across `apps/server/build.rs`, `xtask`, and the server runtime.

## Current State

- Dedicated foundation crate `crates/libs/rustok-manifest` implemented.
- Pure validators for slugs, UI classifications, and acyclic dependency graphs implemented.
- Deterministic snapshot hashing implemented with roundtrip and invariant unit tests.

## Profile verification

At `801062e685` the [release selector](../src/bin/rustok-release-composition.rs)
passed 8/8 tests and `manifest_tests` passed 11/11. The library passed
23/24. Reproduce with `cargo test --locked -p rustok-manifest` and each of
`--bin rustok-release-composition`, `--test manifest_tests` and `--lib`.

- [ ] Resolve [`marketplace_server_features_follow_reviewed_membership`](../src/native_build.rs).
  The test assumes every stock owner plus seven additions. Stock selects 60.
  [Marketplace](../../../../modules.marketplace.toml) adds seven but omits
  `automation` (66). Confirm the intended membership with the profile owner
  and test both additions and omissions. Keep Automation opt-in explicit.
- [ ] The selector accepted Core + Product + Taxonomy without Inventory
  or Pricing. The [Product package](../../../modules/rustok-product/rustok-module.toml)
  declares both as deployment co-requisites. Verify the calling admission
  paths check package metadata and version ranges before build dispatch,
  including edited input that bypasses preview. Reuse
  [`parse_package_corequisites`](../src/lib.rs). Avoid reverse dependency cycles.
- [ ] Use [all shipped inputs](../../../../docs/modules/module-presets-plan.md#module-interaction-review)
  to compare server, worker and client selection. Check omitted and extra
  transitive runtime features. Cover standalone Admin with Automation and
  compare its selected features with the embedded host for the same intent.
  Keep package discovery with callers and pure graph checks here.

## Milestones

- [x] **Milestone 1**: Create `crates/libs/rustok-manifest` with canonical DTOs, parsing, and pure validation rules.
- [x] **Milestone 2**: Author ADR `2026-10-15-rustok-manifest-foundation-library.md` and index it in `DECISIONS/README.md`.
- [x] **Milestone 3**: Register `rustok-manifest` in root `Cargo.toml` workspace dependencies.
- [x] **Milestone 4**: Adopt `rustok-manifest` in `apps/server/build.rs` to replace duplicate internal structs.
- [x] **Milestone 5**: Adopt `rustok-manifest` in `xtask` to replace local types in `manifest_io.rs` and `xtask_types.rs`.
- [x] **Milestone 6**: Run scoped verifications (`cargo check -p rustok-manifest`, `cargo test -p rustok-manifest`, `cargo xtask validate-manifest`, `cargo xtask module validate blog`, `cargo xtask generate-registry`).

## Verification

- `cargo check -p rustok-manifest`
- `cargo test -p rustok-manifest`
- `cargo check -p xtask`
- `cargo xtask validate-manifest`

## Update Rules

Synchronize this plan synchronously whenever the foundation contract, schema version, or consumer integration boundaries change.
