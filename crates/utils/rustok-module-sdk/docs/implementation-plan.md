# Implementation Plan for `rustok-module-sdk`

## Scope

Own the canonical external WIT package and generated Rust guest bindings used
by author templates and the isolated module build pipeline. The SDK does not
own marketplace, build orchestration, runtime policy, capability authorization,
or host infrastructure.

## Current State

- [x] Package the single canonical `module-runtime` WIT world.
- [x] Generate guest imports, `Guest`, and the public export macro with
  Bytecode Alliance `wit-bindgen`.
- [x] Generate Wasmtime host bindings from the same canonical WIT file.
- [x] Keep the independently versioned project renderer in
  `rustok-module-template` while this crate remains the sole guest binding
  owner.
- [x] Compile the exact rendered fixture with the pinned native Rust component
  target and toolchain in isolated prepublication CI.
- [ ] Prove the resulting component satisfies the canonical worker root
  interface without ambient imports.
- [x] Publish SDK/template identity into the canonical module init/build CLI
  flow. `rustok module init` invokes the template renderer, returns exact SDK
  and template versions in its owner-local outcome, and produces the pinned
  source manifest consumed by the isolated build request.

## Exact prepublication component fixture

The [Rendered WASI Component Evidence workflow](../../../../.github/workflows/rendered-wasi-component.yml)
renders the actual standalone template through its owner, checks the exact
guest host-contract test and compiles the unchanged rendered sources with
Rust 1.100.1 and `wasm32-wasip2`. The current SDK release `0.1.0` was not
present in the crates.io index when preparing this fixture. CI therefore
uses an explicit command-line Cargo patch for this checkout's SDK only,
verifies the resolved identity, and generates a fixture lockfile. The
rendered Cargo.toml is not edited. The worker's existing binary validator
compares the real component's top-level import/export surface with the
canonical SDK WIT contract; the retained evidence binds source-file digests,
fixture lockfile, source revision and component digest.

This is **prepublication** evidence, not a published SDK lock, actual
`module init` success through crates.io, full worker WIT decoding, sandbox
execution, remote build admission or deployment.
[Run 51891598797](https://github.com/RusTokRs/RusTok/actions/runs/51891598797)
on `d1155b6` passed the real ten-file renderer, exact generated host
contract test, source guards and native WASI P2 build, preserving the
rendered files. The actual binary passed parser validation but the worker
root-interface comparison failed with `Mismatch`. The exact emitted root
names will be retained before admission in the next run to identify the
difference; the admitted WIT surface remains unchanged. Public registry
publication, canonical CLI lockfile, worker validation and execution remain
open.

The SDK and template package manifests declare their own unchanged
`0.1.0` release identities in accordance with the
[accepted worker decision](../../../../DECISIONS/2026-07-16-module-build-worker-transport.md#consequences).
Workspace version inheritance had drifted from the independent provenance
contract; the source guard now rejects that inheritance for either package
without hardcoding the next release's number. No version bump or publication
is performed.

## Completion Condition

The SDK slice is complete when the canonical CLI can initialize a buildable
component from the current template, the isolated worker validates its produced
WIT surface, and no repository-owned caller maintains a duplicate ABI model.
