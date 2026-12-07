# forum 21o topic merge native admin

Status: source-ready / unvalidated.

This owner note records the source boundary checked by `verify-forum-topic-merge-admin-ui.mjs`. It is a maintainer handoff, not evidence of execution: tests, Cargo, formatting, and CI were not run by the implementation agent, and runtime execution or evidence admission remains maintainer-owned.

## Source contract

- Owner note for `forum 21o topic merge native admin`.
- Verifier: `scripts/verify/verify-forum-topic-merge-admin-ui.mjs`.

The direct authenticated native server-function path gets the publisher from
the host as `rustok_core::events::TransactionalEventBus`. The transport selector
never causes an implicit retry through the other transport. Native admission calls
`rustok_api::is_tenant_module_enabled(..., "forum")` before invoking the owner.
A disabled module therefore fails closed. No native DTO accepts an access token.

## Maintainer boundary

- Source markers and contract paths below are retained for maintainer review only.
- No runtime result, migration application, or admission decision is claimed here.
- marker: # FORUM-21N admin topic merge workflow
- marker: `source_ready_maintainer_execution_pending`
- marker: crates/modules/rustok-forum/contracts/forum-topic-merge-admin-ui.json
- marker: explicit GraphQL-only adapter state
- marker: never serializes that token into the client component
- marker: No command above was run by the implementation agent
- marker: # FORUM-21O native Leptos admin topic-merge transport
- marker: crates/modules/rustok-forum/contracts/forum-topic-merge-native-admin.json
- marker: direct authenticated native server-function path
- csr = ["leptos/csr"]
