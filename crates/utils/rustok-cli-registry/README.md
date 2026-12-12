# rustok-cli-registry

Public surface and contract invariants are documented in [CRATE_API.md](CRATE_API.md).

## Purpose

`rustok-cli-registry` owns the selected distribution command provider registry
for the RusToK platform CLI.

## Responsibilities

- Expose the command providers selected for the current platform distribution.
- Keep provider aggregation outside the user-facing CLI runner.
- Stay independent from `apps/server`, direct domain crates and terminal parsing.
- Compose operational policy handles through the selected `rustok-distribution`
  registry before constructing providers; the checked-in CLI feature selection
  must track the native deployment composition.
- Provide the generated registry entrypoint for module-local `cli/` adapters.

## Entry Points

- `SelectedDistributionRegistry`
- `selected_distribution_registry`
- Generated source: `src/generated.rs`

## Interactions

- Depends on `rustok-cli-core`, `rustok-runtime`, and the explicitly selected
  provider adapter crates.
- Consumed by `rustok-cli`.
- Generated distribution code updates `src/generated.rs` from `[provides.cli]`
  metadata and root `cli-registry.toml` when command providers are selected.
- Module-local CLI scaffolding uses the same generator to prepare the
  registry source from the candidate module and Cargo manifests.

See [docs](docs/README.md).
