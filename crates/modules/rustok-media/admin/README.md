# rustok-media-admin

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI package for the `rustok-media` module.

## Responsibilities

- Exposes the module-owned media library surface used by `apps/admin`.
- Keeps the FFA boundary explicit: Leptos-free presentation/form/state helpers live in `src/core.rs` (including busy-key, upload success, detail row, translation form, dimensions and usage card policy), transport calls live in `src/transport/`, and rendering lives in `src/ui/leptos.rs`.
- Uses native Leptos `#[server]` functions as the default internal data layer for list/detail/translations/delete/usage.
- Preserves the existing GraphQL and REST transports in parallel:
  - GraphQL remains the fallback for list/detail/translations/delete/usage.
  - REST remains the upload path.
- Participates in manifest-driven admin composition through `rustok-module.toml`.

## Entry Points

- `MediaAdmin` - root admin view rendered from the host admin registry.
- `src/core.rs` - framework-agnostic admin helpers reused by render adapters.
- `src/transport/` - module-owned native/GraphQL/REST facade with dedicated `native_server_adapter.rs`, `graphql_adapter.rs`, and `rest_adapter.rs` files.

## Interactions

- Consumed by `apps/admin` via manifest-driven `build.rs` code generation.
- Uses `rustok-media::MediaService` on the server-function path with the DB and storage runtime from `HostRuntimeContext`.
- Keeps the existing `rustok-media` GraphQL and `/api/media` REST contracts intact. CSR sends tenant slugs through the transport header rather than UUID variables; the owner resolves authenticated tenant authority. Existing explicit UUID callers remain supported.

## Documentation

- [CRATE_API.md](CRATE_API.md)
- See [platform docs](../../../../docs/index.md).

The Leptos image picker reuses the Media library read and can be embedded in other admin
modules. Media filters active, ready images before counting and paginating, so unrelated
files do not consume picker slots. Filename search applies on the server across the
whole filtered library and returns to page one when the search is applied. Reapplying
the current first-page search refreshes the owner read. An out-of-range page triggers
one fresh first-page read with the same search and scope; the request identity remains
separate from the displayed page so stale results cannot be selected. The picker
returns only a Media UUID; the consuming
owner must still validate that reference before writing it.

Library pagination stops at the current server total; successful uploads/deletes return to page one. A current successful out-of-range read resets to page one and fetches again. Paging is disabled during mutations. Every deletion response, including an unconfirmed failure, refreshes list, usage and detail without replaying the mutation. Mutations are exclusive within the view and ignore completion from a superseded Auth scope or tenant. Translation edits require the current successful translation read. Library, usage, detail, translation and picker resources carry non-secret scope and request identity, not credentials; stale results cannot be selected or applied. These are client presentation fences, not server authorization. Browser verification remains pending.
