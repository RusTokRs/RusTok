# rustok-module-sdk

Public surface and contract invariants are documented in [CRATE_API.md](CRATE_API.md).

## Purpose

`rustok-module-sdk` is the product-neutral Rust author SDK for untrusted RusToK
module components. It packages the canonical WIT world and generates guest
bindings with Bytecode Alliance `wit-bindgen` tooling.

## Responsibilities

- Own the single canonical `rustok:module@1.0.0/module-runtime` WIT source.
- Generate Rust imports, the guest `Guest` trait, and the public component
  export macro from that source.
- Provide the opt-in capability-only WASI P2 guest runtime for `no_std`
  authors, without ambient WASI host services.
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

Both exact rendered checkout-SDK fixtures pass component root, extracted WIT
signature and Wasmtime verification. SDK/template publication and canonical
registry-backed CLI lockfile evidence remain pending; the strict worker
cache gate currently refuses 12 build-script dependencies in each real
fixture. See the [implementation evidence](./docs/implementation-plan.md#capability-only-guest-runtime).

See the [local documentation](./docs/README.md).
