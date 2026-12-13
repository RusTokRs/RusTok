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

The build worker compiles guest crates with the pinned component toolchain and
then derives the WIT surface from the produced component. Admission rejects an
artifact whose imports, exports, package, world, or package version differs
from the immutable build request.

## Related documents

- [Implementation plan](./implementation-plan.md)
- [Crate README](../README.md)
- [CRATE_API](../CRATE_API.md)
