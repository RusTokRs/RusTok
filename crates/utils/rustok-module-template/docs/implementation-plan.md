# Implementation Plan for `rustok-module-template`

## Scope

Own the independently versioned canonical Rust component project template.
Filesystem mutation, Cargo execution, builds, publication, admission, and
runtime execution remain outside this crate.

The template may document host integration boundaries, but it must not invent
host capabilities or link host-only crates into a standalone Component Model
guest.

## Current State

- [x] Render a standalone Rust edition 2024 `cdylib` project targeting native
  `wasm32-wasip2`.
- [x] Pin the Rust toolchain and exact `rustok-module-sdk` release.
- [x] Render the canonical source manifest with bundled command and settings
  schemas, permissions, localization, and a brokered Events capability.
- [x] Render a fail-closed dependency policy and host-side SDK contract test.
- [x] Validate the rendered source manifest through the owner contract.
- [x] Render and validate a bounded local Component sandbox scenario with an
  exact Events grant, fixture response, input, limits, and expected output.
- [x] Render an Index compatibility guide that distinguishes standalone guests
  from native source modules and rejects direct `rustok-index`/PostgreSQL access.
- [x] Guard the absence of an invented `platform.index` capability while no
  admitted standalone Index broker contract exists.
- [x] Connect create-new writes and lockfile generation through the owner-local
  `rustok module init` CLI provider.
- [x] Compile the rendered fixture with the pinned native component target in
  isolated prepublication CI evidence.
- [x] Verify the compiled component's exact admitted root WIT surface in
  prepublication CI.
- [x] Execute the exact rendered scenario with the real local Wasmtime
  harness.
- [ ] Add executable standalone Index integration only after a host-owned,
  versioned, capability-constrained broker contract is implemented and admitted.

## Rendered guest verification

The [Rendered WASI Component Evidence](../../../../.github/workflows/rendered-wasi-component.yml)
workflow renders the exact ten files with the owner renderer into a fresh
outside-workspace directory, runs one generated host contract test, and
compiles the pinned native WASI P2 target without changing the rendered
files. The current SDK has not been published to crates.io at version
`0.1.0`; a checkout-only Cargo patch and explicit fixture lock are used for
prepublication evidence. The worker checks the actual binary's admitted
root interface and records the digest.
[Run 51891598797](https://github.com/RusTokRs/RusTok/actions/runs/51891598797)
on `d1155b6` passed rendering, the generated host-contract test and
native WASI P2 compilation, but the real binary's root-interface comparison
failed with `Mismatch`. A bounded root-name diagnostic is added before
admission to identify the difference without relaxing policy. This fixture
does not bypass or claim the canonical CLI's strict published lockfile policy,
full worker WIT decoding, or deployment acceptance.

[Run 51893633393](https://github.com/RusTokRs/RusTok/actions/runs/51893633393)
showed fourteen ambient WASI imports (environment, exit, console/terminal,
clock and IO) alongside the intended broker import. The rendered guest
now uses target-gated `no_std`, `alloc::string::String` and the SDK's
`guest_runtime!()` macro, preserving native host-test behavior and the
same external WIT contract. [Run 51895545777](https://github.com/RusTokRs/RusTok/actions/runs/51895545777)
on `8ed257d` passed all three exact tests, compile and actual worker root
interface: one broker import, one `run` export, zero ambient WASI imports.
[Run 51897848496](https://github.com/RusTokRs/RusTok/actions/runs/51897848496)
on `4adee57` passed the actual Wasmtime execution of the same binary:
two exact scenario successes, one larger UTF-8 round trip, and both
ungranted and wrong-topic refusal controls. No ambient allowance is added.

The SDK and template package manifests declare their own unchanged
`0.1.0` release identities in accordance with the
[accepted worker decision](../../../../DECISIONS/2026-07-16-module-build-worker-transport.md#consequences).
Workspace version inheritance had drifted from the independent provenance
contract; the source guard now rejects that inheritance for either package
without hardcoding the next release's number. No version bump or publication
is performed.

## Completion Condition

The template is complete when the canonical CLI creates a locked standalone
project, generated documentation accurately describes every available host
boundary, and isolated CI proves that the exact rendered fixture exports only
the admitted WIT surface.
