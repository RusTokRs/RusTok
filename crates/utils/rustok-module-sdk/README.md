# rustok-module-sdk

Public surface and contract invariants are documented in [CRATE_API.md](CRATE_API.md).

## Purpose

`rustok-module-sdk` is the product-neutral Rust author SDK for untrusted RusToK
module components. It packages the canonical WIT world and generates guest
bindings with Bytecode Alliance `wit-bindgen` tooling. Maintainers regenerate
the checked-in Rust source from canonical WIT before release; guest builds do
not execute binding generators or depend on their build scripts.

## Responsibilities

- Own the single canonical `rustok:module@1.0.0/module-runtime` WIT source.
- Generate Rust imports, the guest `Guest` trait, and the public component
  export macro from that source.
- Provide the opt-in capability-only WASI P2 guest runtime for `no_std`
  authors, without ambient WASI host services. Its local byte comparison
  satisfies the compiler's string/slice equality lowering without libc.
- Expose stable package/world identity constants for author tooling.

## Interactions

Guest crates depend on this SDK, implement `Guest::run`, call the generated
`rustok::module::host::invoke` import for admitted capabilities, and export the
component with `rustok_module_sdk::export!(Module)`. The neutral host executor generates
its Wasmtime bindings from the same WIT file; neither side hand-maintains ABI
structs.

The SDK has no server, database, marketplace, AI, Alloy, network-client, or
platform-runtime dependency.

`rustok-module-template` versions and renders the canonical standalone author
project separately; the SDK remains the sole WIT/bindings owner.

## Entry Points

- `Guest`
- `rustok::module::host::invoke`
- `export!(ComponentType)` and `guest_runtime!()`
- `SDK_VERSION`, `WIT_PACKAGE`, `WIT_WORLD`, and `WIT_SOURCE`

## Known Limitations / Pending Implementation

Two independently created SDK `0.1.0` release-candidate archives from the same
clean revision match byte-for-byte. Both rendered guests compiled from the
verified unpacked package and passed the strict archive parser, four-archive
cold cache and seed verification, WIT signatures and real Wasmtime execution.
Actual SDK publication, canonical registry-backed CLI lockfile, full isolated
worker build and deployment evidence remain open.
See the [exact candidate evidence](./docs/implementation-plan.md#exact-release-candidate-package).

See the [local documentation](./docs/README.md).
