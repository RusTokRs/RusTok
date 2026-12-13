# rustok-order-admin

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI package for the `rustok-order` module.

## Responsibilities

- Exposes the order operations admin root view used by `apps/admin`.
- Keeps order list/detail/lifecycle UX inside the order-owned package.
- Participates in manifest-driven admin composition through `rustok-module.toml`.
- Consumes the existing `rustok-commerce` GraphQL order transport behind the module-owned `admin/src/transport/mod.rs` facade with `admin/src/transport/graphql_adapter.rs` while UI ownership moves to the module boundary.
- Ships package-owned `admin/locales/en.ftl` and `admin/locales/ru.ftl` bundles declared through `[provides.admin_ui.i18n]`.
- Keeps framework-agnostic order list defaults, filter normalization, presentation policy and detail form-state fallback mapping in `admin/src/core/` so render adapters do not own pagination or selected-detail defaults.
- Keeps Leptos render/bind code in `admin/src/ui/leptos.rs`; `admin/src/lib.rs` only wires modules and re-exports `OrderAdmin`.

## Entry Points

- `OrderAdmin` - root admin view rendered from the host admin registry.

## Interactions

- Consumed by `apps/admin` via manifest-driven `build.rs` code generation.
- Uses the `rustok-commerce` GraphQL order queries and lifecycle mutations through `admin/src/transport/mod.rs` and `admin/src/transport/graphql_adapter.rs` in parallel with the ongoing ecommerce UI split.
- Reads the effective UI locale from `UiRouteContext.locale`; package-local translations must stay aligned with the host locale contract.

## Auth and selection isolation

The order workspace mounts only for a verified authenticated Auth UI scope.
Each mounted generation captures one credential pair and validates the bootstrap
actor and tenant before using its IDs. List loads, selected-order reads and all
four lifecycle commands reject a retired scope before dispatch or publication.
A route change clears the old selected record and form state, and queues the
latest selection behind the single active operation. Late detail or mutation
reloads cannot replace the newly selected order. A successful mutation refreshes
the list even if its detail selection has changed. The server remains responsible
for authorization and lifecycle invariants; a client fence does not cancel a
request already sent. Unknown status values do not enable lifecycle actions.
Mounted account-switch, route-race and build verification remain pending.

## Documentation

- [CRATE_API.md](CRATE_API.md)
- See [platform docs](../../../../docs/index.md).
