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
