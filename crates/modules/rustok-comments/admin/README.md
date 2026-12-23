# rustok-comments-admin

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI package for the `rustok-comments` module.

## Responsibilities

- Exposes the module-owned moderation/operator surface used by `apps/admin`.
- Uses `src/transport/mod.rs` and `src/transport/native_server_adapter.rs` as the only internal data layer for comments moderation; the pre-FFA `src/api.rs` facade is intentionally absent.
- The browser build depends only on `rustok-comments-ports` for Comments DTOs. The optional owner runtime is enabled by SSR for native owner reads. Both moderation commands still use the selected public port.
- Consumes host-provided `rustok_api::HostRuntimeContext` for native DB access and must not depend on host-wide `AppContext`. Comment and thread status mutations require the host-selected `CommentsThreadPort`, which owns the durable receipt and transactional event writer. An absent provider rejects moderation. The browser retains one exact command per tenant/actor and browser origin in IndexedDB and clears it only after a confirmed owner outcome. Confirmed stale revision and other domain rejections have distinct localized feedback. Thread status changes require the reviewed positive owner status revision and use the same retained journal and durable owner receipts. Reload or thread navigation does not change the command identity. Closing and reopening the tab preserves the local journal while browser storage is retained. Strict atomic compare/exchange prevents overwriting a different command or deleting a successor. The prior session record is migrated without changing its command ID; conflicting records block writes. Clearing site data, eviction and another browser profile remain outside local recovery; the server receipt remains durable. Read and thread-status operations do not publish comment lifecycle facts.
- Does not introduce a new GraphQL or REST transport just for parity; `rustok-comments` has no legacy transport surface.
- Preserves the typed server-derived comment projection and renders it through
  shared `rustok_ui_leptos::RichTextHtml` instead of a package-local HTML sink or a
  plain-text downgrade.
- Participates in manifest-driven admin composition through `rustok-module.toml`.

## Entry Points

- `CommentsAdmin` - root admin view rendered from the host admin registry.

## Interactions

- Consumed by `apps/admin` via manifest-driven `build.rs` code generation.
- Uses `rustok-comments::CommentsService` only for thread list/detail reads inside the native server-function adapter path.
- Preserves existing integrations such as `rustok-blog -> rustok-comments`.

## Documentation

- See [CRATE_API.md](CRATE_API.md) for full contract specification.
- See [platform docs](../../../../docs/index.md).
