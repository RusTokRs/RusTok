# rustok-rbac-admin

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI adapter package for the `rustok-rbac` module.

The assignment dialog discards the selected role after an unconfirmed write.
It refreshes only the target-scoped choices; an operator must select a role
from that fresh list to send another command.

## Responsibilities

- Exposes the RBAC runtime overview, tenant-persisted role catalog, and role create/update/delete and assignment controls used by `apps/admin`.
- Keeps RBAC-specific visibility inside the module package.
- Participates in the manifest-driven admin UI composition path through `rustok-module.toml`.
- Keeps the admin surface in FFA shape: Leptos-free `core.rs`, module-owned dual-path `transport/` facade, and explicit `ui/leptos.rs` render adapter.
- Uses native server functions for SSR/hydrate and the shared `rustok-graphql` client for CSR. Both mutation adapters execute the same `rustok-rbac::graphql::RbacMutation` owner resolvers; native calls use the trusted host request context. Native payload codec failures return a public error without serializer details; server logs record the codec category and stage.

## Entry Points

- `RbacAdmin` - re-exported root admin page component for the module.
- `src/core.rs` - framework-agnostic view-model and error formatting helpers.
- `src/transport/` - build-profile selected native/GraphQL facade, shared operation documents, and both adapters.
- `src/ui/leptos.rs` - Leptos render/bind adapter with role create/update/delete and assignment.

## Role assignment history

The read-only shared grid appears only for a direct session with both
`logs:list` and `users:manage`. Native and standalone clients execute the same
owner query without fallback. The section fetches when opened, passes the
original bound tenant and session, hides old rows on context changes, and
uses the owner's cursor for each page. Optional exact UUIDs match the recorded
target and the author of the change, even after account deletion. Optional
date bounds are inclusive UTC calendar days and combine with both UUIDs. Applying or clearing
changed filters returns to the first page and does not alter the page URL.
The user profile can link to `/modules/rbac?history_user_id=<uuid>` under
the current admin mount. The journal opens with that user only after its
own admission. No date range or cursor is carried by the link.

## Interactions

- Consumed by `apps/admin` via manifest-driven `build.rs` code generation.
- Mounted by the Leptos admin host under `/modules/rbac`; role catalog ownership remains in this package.
- Shows the admitted permission snapshot, canonical owner permission catalog and persisted role grants, including explicitly marked inactive grants.
- Role mutations are authorized, validated, persisted, and invalidated only by the RBAC owner. Native server functions call the same owner resolvers as GraphQL; mutation failures never trigger cross-transport retries. Both transports verify the requested role identity, edit snapshots, and coherent grant lists before the UI applies a creation or edit receipt. Creation must return a custom role.
- Both Leptos transports show known owner refusals. Internal or unclassified
  write failures do not confirm the outcome; check the current role before
  another attempt. Host diagnostics stay server-side.
- A create, edit or delete with no matching receipt rereads the role list on
  the same transport and admits results only in the original tenant/session.
  The form stays open for review, without allowing a repeat submission. If
  the catalog read fails, retry the read before starting a new role form.
  Both transports reject non-persisted or duplicate role identities, missing
  snapshots and incoherent permission sets before publishing a catalog. A
  valid empty catalog is distinct from a failed read.
- Read admission matches GraphQL (`settings:read` or `users:read`); an unavailable composed policy reader fails closed.

- All role mutations require the tenant and session scope from the overview
  on the selected transport. If only the fallback read succeeds, the page
  stays read-only until reloaded on its write transport. The owner still
  rechecks permissions independently.
- Assignment uses the selected tenant role UUID/slug and user UUID, and
  shows confirmation only after a matching owner receipt. An empty choice
  list is valid. A nil or duplicated UUID, duplicated slug, or missing
  label rejects the whole preview rather than letting a form pick a row.

## Documentation

- [CRATE_API.md](CRATE_API.md)
- See [platform docs](../../../../docs/index.md).
