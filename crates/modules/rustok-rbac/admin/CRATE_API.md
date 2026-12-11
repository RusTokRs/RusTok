# rustok-rbac-admin / CRATE_API

## Platform Capability Bindings
- Implements Leptos FFA UI components for RBAC runtime overview, role create/update/delete/assignment, and permissions inspection.
- Integrates with `rustok-grid-leptos`, `rustok-ui-leptos`, `rustok-ui-transport`, `rustok-graphql`, `rustok-ui-core`, `rustok-ui-i18n`, and `rustok-auth-ui`.

## Domain Collaborations
- Collaborates with `rustok-rbac` for system roles, permissions catalog, policy matrices, and the authoritative `RbacMutation` resolvers.
- Collaborates with `apps/admin` as a registered admin module package.

## Public surface
- `pub use ui::leptos::RbacAdmin`: Root admin view component for RBAC operations.

## Minimum Contract Set

### Input DTOs/Commands
- Role catalog view models, permission definitions, and module-declared capability bindings.

### Domain Invariants
- FFA boundary separation: `core/` contains no UI framework types.
- Native server functions consume host-provided `HostRuntimeContext`, including the same role writer and module-availability handles used by GraphQL.
- Both native and GraphQL mutations invoke the exact same `rustok-rbac::graphql::RbacMutation` owner resolvers; the UI adapters contain no direct SQL or parallel role-write policy.
- Role and permission metadata use the RBAC owner reads and the same tenant policy provider as GraphQL. An unavailable policy rejects bootstrap rather than returning misleading permission states.
- Permission editor input is normalized in the framework-agnostic core; permission ownership, availability, actor-ceiling and dormant-grant checks remain owner-enforced.

### Events / Outbox Side Effects
- The adapter emits no duplicate domain events and does not mutate database rows directly. The RBAC owner owns transaction commit, durable permission-invalidation generation, and local/distributed cache invalidation.

### Errors / Failure Codes
- Native/GraphQL transport errors are preserved through `UiTransportError`; owner errors are surfaced through the role editor's error signal.
- Both transports forward the editor's original metadata snapshot with changed names or descriptions, and original grant snapshot with a changed grant set. A conflict keeps the editor open for manual reconciliation.
- Both transports preserve the full routed content locale so saved role names match the role directory.
- Editing requires the selected role UUID and slug; either transport checks the update receipt. Both Leptos transports omit unchanged metadata. A removed description is explicit null and leaving a form unchanged sends no mutation.
- Deletion sends the confirmed UUID, slug, grant snapshot and metadata snapshot through either transport and requires a matching owner receipt.
- Native role writes require the overview tenant UUID and authenticated session. Standalone GraphQL role writes require the original routed tenant and bearer session. A fallback read cannot authorize a different write transport.
- Mutations are at-most-once and never retry through the other adapter after an uncertain result.
