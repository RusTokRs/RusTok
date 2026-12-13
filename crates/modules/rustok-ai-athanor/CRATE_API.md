# rustok-ai-athanor / CRATE_API

## Public surface

The standalone `rustok-athanor` executable takes a trusted indexed project
and a fresh private output directory. It prints the local HTML entry point
on success. Missing snapshots, invalid input, output collisions and failed
projections return a nonzero exit status. No HTTP endpoint is registered.

The following Rust API requires the optional `rag` feature.

The same feature exposes `--context <indexed-project> <tenant-uuid>`.
The [operator guide](README.md#local-ai-context) defines input and output
limits. The entry point consumes `RagRetrievalPort` through the AI
coordinator and emits a serialized `ChatMessage` with citations. Only the
library's explicit ingestion API can publish chunks.

### Constants & Configuration
- `ATHANOR_SOURCE_ID`: stable source identifier for Athanor RAG providers.
- `AthanorRagConfig`: configuration descriptor (`root`, `tenant_id`, `max_atoms`).

### Adapters & Providers
- `AthanorRagAdapter`: first-party RAG adapter implementing `RagRetrievalPort` and `RagIngestionPort`.

## Platform Capability Bindings
- **RAG Retrieval & Ingestion Seam**: Exposes Athanor embedded knowledge search and chunk ingestion to `rustok-ai`.
- **Determinism & Snapshot Publication**: Publishes deterministic RAG chunks into canonical snapshot stores.
- **Fail-Closed Vector Boundary**: Vector retrieval remains fail-closed until Phase 9 vector adapter availability.

## Domain Collaborations
- **`rustok-ai`** owns the provider-neutral retrieval and ingestion ports. Only this separate build imports them.
- **`athanor-core`**: Snapshot store and knowledge publication engine.
- **`athanor-app`**: Project search composition and text extraction.

## Minimum Contract Set

### Input DTOs/Commands
- `AthanorRagConfig`: initialization parameters (`root`, `tenant_id`, `max_atoms`).
- `RagSearchRequest`: search query parameters and candidate limits.
- `RagIngestRequest`: chunk ingestion batch definition.
- `RagExpandRequest`: candidate expansion and atom resolution request.

### Domain Invariants
- **Non-Swallowed Errors**: Snapshot storage, search, or ingestion failures must return typed `RagError` variants.
- The operator selects one trusted project with an in-project store and a
  non-nil tenant UUID. Published chunks must have that owner and a valid
  `athanor` source. A source filter can be empty or select only `athanor`.
- One adapter pins one snapshot on first retrieval. Construct a new adapter
  to observe another revision. Ingestion always checks the latest store.
- **Zero Capacity Prohibition**: `max_atoms` must be non-zero during configuration validation.

### Events / Outbox Side Effects
- Only ingestion publishes atomic snapshot batches to Athanor storage.
  Context retrieval builds a disposable search index outside the project.
  Neither path sends prompts or emits platform events.

### Errors / Failure Codes
- `RagError`: domain error types (e.g. `InvalidLimit`, `Provider`, `MissingAtom`).

