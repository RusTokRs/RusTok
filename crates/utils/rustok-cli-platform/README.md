# rustok-cli-platform

## Purpose

`rustok-cli-platform` owns platform-level CLI command providers that are not part
of a domain module and do not belong in the terminal runner.

## Responsibilities

- Provide platform/core command providers for `rustok-cli-registry`.
- Execute queued build plans through `core rebuild` without a server dependency.
- Keep platform command execution outside `rustok-cli`.
- Depend only on CLI contracts and narrowly required data-format helpers.
- Stay independent from `apps/server` and domain modules.

## Entry Points

- `PlatformCommandProvider`
- `command_provider`

## Interactions

- Depends on `rustok-cli-core`.
- Is selected through `cli-registry.toml` and generated into
  `rustok-cli-registry`.
- Is consumed by `rustok-cli` only through the selected registry.

See [docs](docs/README.md) and [CRATE_API.md](CRATE_API.md).

For a completed Blog composition candidate, `core rebuild --handoff --build_id <uuid>`
reads its bound base, target, and request hashes without rebuilding. The output
is a build-input handoff, not proof of a release or activation.

For a queued, running, or successfully compiled Blog candidate,
`core rebuild --build-id <uuid> --release-input <new-file>` creates the exact
`modules.toml` used for release preparation. The command does not claim
the build or start a local compiler. It returns the candidate binding and the
file's lowercase `manifest_sha256` without printing its contents. Pass the
file as `RUSTOK_MODULES_MANIFEST` and that digest as
`RUSTOK_MODULES_MANIFEST_SHA256` to the release builder. The output path must
not already exist. Export does not check serving freshness or authorize a
rollout.
