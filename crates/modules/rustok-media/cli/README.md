# RusToK Media CLI

Operational command adapters for the Media module.

## Responsibilities

- Parse Media maintenance commands through the shared CLI runtime.
- Invoke Media and storage owner contracts.
- Emit structured command results.

## Interactions

This crate depends on `rustok-media`, `rustok-storage`, and `rustok-cli-core`; it does not own media policy or storage state.

## Entry points

- `src/lib.rs` — command registration and dispatch.

## Documentation
- [CRATE_API.md](CRATE_API.md)

See the [Media documentation](../docs/README.md) and the [module documentation map](../../../../docs/modules/_index.md).

- `media inventory --tenant-id <uuid> --limit 100`: read-only owner inventory,
  including unconfirmed PUT observations. Findings are not deletion authority.

- Add `--verify-checksums` to inventory to stream SHA-256 of listed, canonical, size-matched Ready blobs. This is opt-in, sequential, read-only and may incur provider read/egress costs. The ordinary inventory remains metadata-only.

- `media verify-references --tenant-id <uuid> --writers-drained`: independent
  database-first read-only Ready blob and active asset reference validation on
  the selected existing Local Storage root. Exit 1 on mismatch or unresolved
  PUT. No repair, deletion or serving authorization.
