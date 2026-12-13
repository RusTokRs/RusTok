# Athanor ownership

[Build and operate the standalone tool](../README.md) from this directory's
parent. The viewer delegates graph projection to the pinned Athanor
application. Athanor owns project configuration, snapshots, storage,
relationships and search. The output is a local derivative of a single
snapshot. There is no registration in the RusToK module registry.

The optional library supports structural expansion, canonical chunk
publication and lexical retrieval through the public Athanor application
API. Both the report and the adapter read the same project configuration.
Before switching an existing integration, check the selected storage path
in `athanor.toml` against the existing canonical store. The adapter formerly
looked at `.athanor/config.toml`. Reconcile any project-specific settings
before publishing new data. The cutover never copies or deletes snapshots.

## Binding the optional AI operation

The [local executable](../src/main.rs) is the only composition root for this
operation. Its `rag` build constructs a request-scoped
[`AthanorRagAdapter`](../src/adapter.rs) and passes it as
`Arc<dyn RagRetrievalPort>` to the existing
[`RagCoordinator`](../../rustok-ai/src/rag.rs). The coordinator ranks the
evidence in search order, builds citations and renders an untrusted user
message. No separate module has to discover or register the pair.

Use a fresh adapter for each retrieval. The first read pins one validated
snapshot. A concurrent publication cannot change the evidence between
search and expansion. A new adapter sees the new snapshot. Publications
load current storage independently and check ownership before starting a
batch. Keep the project under a single trusted writer. Never bind a
long-lived adapter across requests or route a client-supplied project
path or tenant into this executable.

The query uses an isolated temporary search directory. The project index
and graph are left in place. Ordinary entities use their snapshot revision.
Published chunks retain the document revision and UTF-8 byte range. Only
the stable key and kind enter evidence metadata. Raw entity payloads and
document metadata stay with the provider.

See the [implementation plan](implementation-plan.md) for verification.
