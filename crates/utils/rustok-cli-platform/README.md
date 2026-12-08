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

For a completed Blog or Forum composition candidate, `core rebuild --handoff --build_id <uuid>`
reads its bound base, target, and request hashes without rebuilding. The output
is a build-input handoff, not proof of a release or activation.

For a queued, running, or successfully compiled Blog or Forum candidate,
`core rebuild --build-id <uuid> --release-input <new-file>` creates the exact
`modules.toml` used for release preparation. The command does not claim
the build or start a local compiler. It returns the candidate binding and the
file's lowercase `manifest_sha256` without printing its contents. Pass the
file as `RUSTOK_MODULES_MANIFEST` and that digest as
`RUSTOK_MODULES_MANIFEST_SHA256` to the release builder. The output path must
not already exist. Export does not check serving freshness or authorize a
rollout.

For Blog and Forum release preparation, an operator with access to the build
database and the source CAS can publish a data-only composition overlay:

```sh
rustok-cli core rebuild --build-id "$BUILD_ID" \
  --release-overlay-cas /absolute/source-cas \
  --platform-source-digest "$REVIEWED_CODE_SHA256"
```

The code digest must have the form `sha256:<lowercase hex>`. The output contains
an `overlay_digest` and an independent binding to the validated build, base and
target compositions, raw manifest bytes, and supplied code identity. Exact
retries reuse the same CAS object. To verify the overlay and materialize the
manifest without rebuilding, repeat the command with
`--release-overlay-digest "$OVERLAY_SHA256" --release-input /path/to/new/modules.toml`.
The CLI reloads the durable candidate rather than trusting the stored overlay's
identity, and never overwrites the destination. Pass the exported file and its
`manifest_sha256` to the release builder as described above.

The source overlay is not a platform code archive, an approval, or a signed
release. This does not verify the code archive's review, reserve the active
revision, enqueue the trusted worker, or activate a release.
