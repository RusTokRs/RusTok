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

- [x] [`marketplace_server_features_follow_reviewed_membership`](../src/native_build.rs)
  now asserts the existing reviewed Marketplace membership: seven additions
  and omission of optional Automation. Separate feature assertions preserve
  Workflow-only builds and the Automation → Workflow dependency. Run the
  updated Rust test as part of profile verification.
- [ ] The selector accepted Core + Product + Taxonomy without Inventory
  or Pricing. The [Product package](../../../modules/rustok-product/rustok-module.toml)
  declares both as deployment co-requisites. Verify the calling admission
  paths check package metadata and version ranges before build dispatch,
  including edited input that bypasses preview. Reuse
  [`parse_package_corequisites`](../src/lib.rs). Avoid reverse dependency cycles.
  The release selector now reads the package evidence from its source
  checkout rather than the reviewed snapshot's temporary directory. The
  [pure deployment validator](../src/deployment.rs) checks selected package
  identity, exact pins, ordinary dependencies and co-requisite version
  ranges independently of tenant defaults. The [focused CI](../../../../.github/workflows/native-release-package-admission.yml)
  exercises the actual release admission helper. [Run 51824466706](https://github.com/RusTokRs/RusTok/actions/runs/51824466706)
  on `cbdf81a059ab8dd58696795be3acadb66669eb49` passed the four exact
  selector regressions, the seven-profile Admin test and scoped formatting.
  The worker now checks package facts from the materialized CAS source before
  feature admission; [run 51823838837](https://github.com/RusTokRs/RusTok/actions/runs/51823838837)
  passed both exact workspace regressions. [Run 51824819397](https://github.com/RusTokRs/RusTok/actions/runs/51824819397)
  on `a5b57e6e0dd98d44b9efad38f4cdbf649a2191f2` passed both regressions
  and scoped worker formatting.
  Host native candidate preflight now checks all selected package facts,
  including owners disabled by tenant defaults; [host CI](../../../../.github/workflows/native-host-package-admission.yml)
  [run 51824961923](https://github.com/RusTokRs/RusTok/actions/runs/51824961923)
  passed all three exact server tests, including disabled-default and Admin
  parity controls. The broad server fmt check found inherited Search metrics
  formatting as well as our test assertion; the focused manifest-owner fmt
  correction and [run 51826991400](https://github.com/RusTokRs/RusTok/actions/runs/51826991400)
  on `3dd559d38d1054d5dfbc3ba41147c5533729e95b` passed all three exact tests
  again and scoped manifest formatting. No installed release evidence is implied.
- [ ] Use [all shipped inputs](../../../../docs/modules/module-presets-plan.md#module-interaction-review)
  to compare server, worker and client selection. Check omitted and extra
  transitive runtime features. Cover standalone Admin with Automation and
  compare its selected features with the embedded host for the same intent.
  Keep package discovery with callers and pure graph checks here.
  The standalone Leptos selector now selects the existing `ui-automation`
  feature exactly when Automation is reviewed, matching the embedded
  host's `mod-automation` weak feature edge. The new focused regression
  compares all seven tracked compositions, including Marketplace's omission,
  and checks independent Workflow and Storefront selection. [Run 51824466706](https://github.com/RusTokRs/RusTok/actions/runs/51824466706)
  passed this exact regression and scoped formatting. Mounted client
  operations and actual builds remain open.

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
