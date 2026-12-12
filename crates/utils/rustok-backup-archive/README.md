# RusTok backup archive packing and verification

Offline prerequisite for platform restore. The verifier never extracts paths,
connects to PostgreSQL or Storage, changes a manifest, or admits traffic.

```sh
cargo run -p rustok-backup-archive -- verify platform-backup.tar
```

## Pack an already captured recovery point

Prepare a **private and immutable** staging directory. The operator or capture
process must already have obtained a coordinated PostgreSQL + Storage copy,
for example by draining writers and deletion jobs before capturing both.
The packer does not connect to PostgreSQL or freeze a running installation.

- `postgres.dump`: the staged custom-format dump.
- `capture.json`: source identity and the ordered inventory of permanent objects.
- `objects/00000000`, `objects/00000001`, etc.: exactly the files listed in
  inventory order; omit this directory when the inventory is empty.

```json
{
  "source_release": "1.2.3",
  "postgres_major": 16,
  "objects": [{"store": "media", "key": "attachments/example", "source_version": null}]
}
```

```sh
cargo run -p rustok-backup-archive -- pack ./staging ./platform-backup.tar
cargo run -p rustok-backup-archive -- verify ./platform-backup.tar
```

Run in a private destination directory. Packing streams the files into a
private temporary archive, computes digests, verifies the result, then
publishes without overwriting any existing archive. No credentials or target
deployment settings are accepted in the inventory.

## Format 1

Use an uncompressed tar of regular files, in this order:

1. `postgres.dump`: a PostgreSQL custom-format dump.
2. `objects/00000000`, `objects/00000001`, and so on: raw bytes, one entry per
   permanent Storage object. An empty Storage inventory is valid.
3. `manifest.json`: the JSON record below, then standard tar end blocks.

```json
{
  "format_version": 1,
  "source_release": "1.2.3",
  "postgres_major": 16,
  "database": {"bytes": 1234, "sha256": "<lowercase hex SHA-256>"},
  "objects": [{
    "store": "media",
    "key": "attachments/example",
    "source_version": null,
    "payload": {"bytes": 567, "sha256": "<lowercase hex SHA-256>"}
  }]
}
```

The list is in payload order. The logical `store` and exact `key` identify
the object; do not interpret either as a filesystem path. The optional source
version is evidence of the version copied, not a new provider's version ID.
Metadata is limited to 16 MiB and 100,000 objects. Payloads are hashed as
streams without extracting or loading an object into memory.

A valid archive is not evidence of provenance or a consistent capture. A
future capture command must obtain a single PostgreSQL + Storage recovery
point. A future restore must separately validate release/module compatibility
and referenced objects before switching traffic, keep target deployment
settings rather than source topology, and must never treat archive contents
as credentials or instructions. Protect archives as production data. This
utility does not perform live backup capture, restore, or admin actions.
