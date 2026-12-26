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
export. Native host tests expand it to nothing. Do not install another
allocator or panic handler, enable guest threads, or introduce ambient WASI.
The worker checks every locked archive, including inactive targets; no policy
exception is made for the SDK.

The build worker compiles guest crates with the pinned component toolchain and
then derives the WIT surface from the produced component. Admission rejects an
artifact whose imports, exports, package, world, or package version differs
from the immutable build request.

## Related documents

- [Implementation plan](./implementation-plan.md)
- [Crate README](../README.md)
- [CRATE_API](../CRATE_API.md)
