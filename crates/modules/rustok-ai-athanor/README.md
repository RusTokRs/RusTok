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

## Local AI context

Enable the existing `rag` option in this workspace. It adds a local action to
the same executable. Use the project's tenant UUID and a private query file.

```sh
cargo build --locked --release -p rustok-ai-athanor --bin rustok-athanor --features rag
target/release/rustok-athanor --context /path/to/indexed-project "$TENANT_ID" < query.txt
```

The command reads one UTF-8 query from standard input, up to 4096 bytes
including newlines. It prints one RusToK AI `ChatMessage` as JSON, with
`role = "user"`, `name = "rag_context"` and up to eight entries in
`metadata.citations`. Each citation identifies a source, revision and path.
An empty list means that the search completed without a match. Invalid
input, inaccessible data and messages over 64 KiB fail before JSON output.
The query and results are private. Avoid capturing stdout in shared logs.

The local operator must already have access to the whole trusted project.
The UUID selects the expected scope of stored AI documents. It is never
proof of access. A regular project index has no tenant login. Keep one
project and one store per tenant, including any private temporary storage.
The RAG store must be inside the selected project. Check `athanor.toml`
before use. A mismatched document blocks the whole read.

The graph command works with or without this option. Neither command
publishes documents, invokes a model or starts a platform service. No
connector installation, credentials or tenant module switch is required.

## Known Limitations / Pending Implementation

This action prepares cited context for AI. It does not generate an answer.
It searches indexed entity text and explicitly published chunks. It never
opens source files to fill gaps. Search builds a disposable local index
per invocation, which costs time and temporary space on large projects.
Vector retrieval is unavailable. The local checks cover JSONL. Verification
of embedded SurrealDB is pending.

See [owner documentation](docs/README.md), [API](CRATE_API.md) and the
[dedicated build decision](../../../DECISIONS/2026-12-12-standalone-athanor-build.md).
