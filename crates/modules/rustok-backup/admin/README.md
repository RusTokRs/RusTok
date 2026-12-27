# Backup Admin (Leptos)

The native module owns the installation-wide read-only archive catalog at
`/modules/backup`. It uses the platform DataGrid and cursor navigation with
no inferred total; both locales use owner messages. The embedded hydrated
profile calls the native Backup read port through `/api/fn/backup/overview`;
the CSR profile uses the owner GraphQL operation via rustok-graphql.

An ordinary tenant session does not grant host authority. A deployment must
provide independently authenticated host Read or Manage ingress to the
actual API request; the browser never stores or constructs a host token.
The workspace loads after hydration, rejects stale session/page results and
does not include privileged data in pre-rendered HTML.

## Known limitations / pending implementation

The scriptless standalone SSR document does not yet provide the catalog;
interactive embedded/CSR and Next routes are the target of this increment.
The targeted browser profile uses the existing compiled Core CSR host with
a real isolated catalog; it separately probes the mounted native endpoint.
No create, configure, delete, restore or cutover actions are admitted by this
read-only page. Real browser parity and deployment ingress admission remain
open until verified. See the [owner plan](../docs/implementation-plan.md) and
[FFA guide](../../../../docs/UI/module-package-implementation.md).
