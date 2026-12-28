# Rust module author SDK

## Canonical Contract

`wit/module-runtime.wit` is the sole source of truth for the current Component
Model boundary. Its independently deployed package version is an external ABI
identity, not an internal implementation family. The repository keeps one
current Rust model and does not maintain parallel guest contracts.

The world imports one function:

```wit
invoke: func(
    capability: string,
    operation: string,
    input: string,
) -> result<string, string>;
```

The world exports `run(input: string) -> result<string, string>`. Both input and
output strings carry the canonical JSON binding envelope admitted by the module
control plane. A guest receives no WASI or ambient platform imports.

## Host capabilities

The [server routes](../../../../apps/server/src/services/artifact_runtime.rs)
include `platform.data`, `platform.data.objects`, `platform.secrets`,
`platform.http`, `platform.events` and feature-dependent `platform.mcp`.
Every operation needs its own applicable admission and grant. The host
does not expose arbitrary Rust ports, Index or Search source registration,
a general cache client or arbitrary network access.

[Guest publication](../../../modules/rustok-modules/src/capability_events.rs)
uses `ModuleGuestEventEmitted` in a fenced transaction. Success covers
publication only. It cannot establish completion of a consumer effect or
atomicity with an earlier data call. See the [integration profiles](../../../../docs/modules/module-authoring.md#select-an-extension-profile).

## Rust Usage

```rust
#![cfg_attr(all(target_arch = "wasm32", target_os = "wasi", target_env = "p2"), no_std)]

extern crate alloc;
use alloc::string::String;

rustok_module_sdk::guest_runtime!();

struct Module;

impl rustok_module_sdk::Guest for Module {
    fn run(input: String) -> Result<String, String> {
        rustok_module_sdk::rustok::module::host::invoke(
            "platform.events",
            "publish",
            &input,
        )?;
        Ok(input)
    }
}

rustok_module_sdk::export!(Module);
```

The synchronous guest Rust is generated from the single WIT source with
maintainer-side `wit-bindgen-cli 0.63.0` and Rustfmt 1.100.1. The guest
does not depend on the generator, its proc macro or runtime build script.
The generated `src/module_runtime.rs` must never be hand-edited. Use the
pinned Linux x86_64 release archive (SHA-256
`bf4efe883ab70d34a4740253911dda20caf895d58a003af58369506b04684cbe`)
and the pinned toolchain:
```sh
wit-bindgen rust crates/utils/rustok-module-sdk/wit --world module-runtime \
  --pub-export-macro --runtime-path crate::bindings_runtime --format \
  --out-dir crates/utils/rustok-module-sdk/src
rustfmt --edition 2024 crates/utils/rustok-module-sdk/src/module_runtime.rs
node scripts/verify/verify-module-sdk-wit.mjs --check-generated /path/to/wit-bindgen
```
CI checks the exact generator executable digest, independently regenerates
and compares every byte. SDK-owned link and constructor hooks do not duplicate
WIT functions or canonical lowering/lifting. The native host still generates
bindings from this exact WIT file.

`guest_runtime!()` is opt-in at the `no_std` guest crate root: it installs
the target-local, single-threaded `talc 5.1.1` dynamic Wasm allocator using
linear-memory growth, a trap-only panic handler, and the canonical ABI realloc
export. The target-local SDK also supplies the C ABI byte comparison that
LLVM emits for ordinary Rust string and slice equality; it does not link libc
or add a WASI import. Native host tests expand the macro to nothing. Do not install another
allocator or panic handler, enable guest threads, or introduce ambient WASI.
The worker checks every locked archive, including inactive targets; no policy
exception is made for the SDK.

## Prepublication package verification

The [rendered component workflow](../../../../.github/workflows/rendered-wasi-component.yml)
packages the SDK from a clean exact revision using
`cargo package --locked --no-verify -p rustok-module-sdk`. The canonical
repository LICENSE is copied by Cargo through `license-file`, without
changing its contents or SPDX metadata; the SDK package includes its API
contract, WIT, generated source and native author test. The checked-in
[package verifier](../../../../scripts/verify/verify-module-sdk-package.py)
requires the complete exact source inventory, normalized standalone manifest,
clean revision identity, package lock and checksums, then extracts only the
verified regular files into a new directory. CI runs the package's exact
native author API test and compiles the unchanged standalone and Alloy
fixtures against that unpacked SDK. The worker inspects the actual local
compressed archive under strict policy separately from all four locked
registry dependencies. Evidence and the candidate `.crate` are retained in
CI artifacts. No registry record or checksum for the unpublished SDK is
fabricated; the isolated release build remains a later gate.

## Verify an already-published SDK

The same workflow has an explicit manual registry-only mode. It never
publishes a package. After confirming a release exists in crates.io, dispatch
with the exact source revision and SHA-256 from the qualified archive:
```sh
gh workflow run rendered-wasi-component.yml --ref main \
  -f sdk_registry_mode=true \
  -f sdk_release_revision=43d3e7089811147d360ceb0331522b0a77362c6f \
  -f sdk_release_sha256=d87a30804d92031dc305bed30713f26fd98d6355f4285c227305bbc0b97515cc
```
These example identities are the already qualified SDK 0.1.0 candidate,
not authorization to publish it. A later release needs its own exact
qualified revision and archive checksum. Registry mode refuses a missing,
duplicate, yanked or substituted index row, and compares the downloaded
Cargo archive with the source checkout at the exact release commit. It
runs the real module-init command provider to generate the standalone
fixture's lock and validates it without regenerating the lock. The other
fixture resolves directly via Cargo. Neither uses a patch. Both verify the
actual Cargo registry package identity, lock checksum, source files,
all five compressed archives (SDK plus four dependencies), worker cache
stage, immutable seed, component ABI and real Wasmtime. This mode is still
a focused pre-deployment check; mTLS, hardened OCI worker, publication
and runtime admission have their own evidence.

The build worker compiles guest crates with the pinned component toolchain and
then derives the WIT surface from the produced component. Admission rejects an
artifact whose imports, exports, package, world, or package version differs
from the immutable build request.

## Related documents

- [Implementation plan](./implementation-plan.md)
- [Crate README](../README.md)
- [CRATE_API](../CRATE_API.md)
