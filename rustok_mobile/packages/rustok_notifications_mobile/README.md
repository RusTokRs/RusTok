# RusTok Notifications Mobile

Module-owned Flutter UI for the storefront/operator notification inbox. The host provides
`notificationRepositoryProvider` backed by the authenticated GraphQL session; the package never
creates its own client, tenant, locale or session logic.

- `repository.dart`: unread count, cursor-paginated group summaries and group items, bounded
  group-state actions (`MARK_READ` / `MARK_UNREAD` / `ARCHIVE`, one fresh idempotency key per
  press, owner page size 64), and owner-authorized opens. Missing pagination fields, unknown
  wire enums, inconsistent `ALLOWED`/`UNAVAILABLE` decisions and invalid identifiers are errors,
  not empty results. Explicit `UNAUTHENTICATED` / `PERMISSION_DENIED` GraphQL codes map to
  `NotificationAccessException`; link and mixed failures stay ordinary retryable errors.
- `screens.dart`: refreshable group inbox with unread badge, group detail with state filter,
  bounded action feedback ("Updated N of M…" plus the owner continuation hint when `hasMore`),
  and opens that hand the owner-provided route to the host unchanged. A failed list refresh
  retains loaded rows and retries the first page without discarding the cursor; an explicit
  access failure clears the inbox and offers sign-in instead of a futile retry.

Mounted at `/notifications` and `/notifications/:groupKey` by `rustok_frontend_mobile`, and at
`/modules/notifications` by `rustok_admin_mobile`. The host validates owner routes before
navigation; routes whose module is not mounted on mobile surface an explicit
"not available" message.
