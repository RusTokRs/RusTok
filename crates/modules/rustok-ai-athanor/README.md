# Athanor operator build

This directory is an independent Cargo workspace. Its manifest and lock are
the only build inputs that select the pinned Athanor libraries. Build from
the RusToK checkout. The default executable reads a local project and has
no AI runtime dependency, database service, HTTP listener or tenant menu.

## Build and run

From this directory, with access to the pinned upstream repository on the
first build, run

```sh
cargo build --locked --release -p rustok-ai-athanor --bin rustok-athanor
target/release/rustok-athanor /path/to/indexed-project /path/to/new-private-report
```

Use an existing, trusted project indexed with Athanor. For a new project
run the upstream `ath index` in that project first. The viewer uses its
`athanor.toml` and the latest canonical snapshot. JSONL is the default.
For a project configured to use the embedded SurrealDB store, build with
`--features surreal`.

Choose a new directory under an operator-only parent outside public assets.
The command prints the path to `graph/index.html`. Open that local file to
search nodes, filter relationships and inspect entity details. Keep the
whole directory together. A new snapshot requires a new export.

Only use trusted project configurations and storage locations. The local
operator must be authorized to read the entire project. Reports can contain
sensitive paths, code metadata and diagnostics. They are local files, with
no tenant filtering or authentication layer. On Unix the new directory is
owner-only. On other systems use a private parent with appropriate ACLs.
The viewer refuses to replace an existing path.

## Optional retrieval adapter

Enable `rag` in this workspace to compile `AthanorRagAdapter` against the
RusToK AI retrieval and ingestion contracts. This does not change the
ordinary RusToK server. The adapter requires a tenant-bound project,
preserves source identity and rejects unavailable vector retrieval.
The viewer does not ingest data or send prompts.

See [owner documentation](docs/README.md), [API](CRATE_API.md) and the
[dedicated build decision](../../../DECISIONS/2026-12-12-standalone-athanor-build.md).
