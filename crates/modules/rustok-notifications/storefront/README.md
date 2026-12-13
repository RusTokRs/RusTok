# `rustok-notifications-storefront`

Module-owned Leptos storefront package for the notification inbox.

The package exposes a native Leptos server-function adapter over the
transport-neutral `NotificationInboxStorefrontPort`. The owner boundary provides:

- exact authenticated-user unread count;
- bounded group summaries;
- bounded exact-group item pages;
- fresh notification open authorization;
- bounded group mark-read, mark-unread, and archive commands.

Every native endpoint extracts `AuthContext`, `TenantContext`, and `RequestContext`, rejects
auth/tenant mismatch and OAuth service principals, derives the user actor through the
canonical `AuthContext::port_actor` mapping, and composes the owner service from the
materialized notification source registry plus recipient-policy runtime already present
in `HostRuntimeContext`. Reads carry a five-second deadline. Group-state writes
additionally carry the caller-supplied idempotency key. Transport request DTOs contain
no tenant, recipient, or user identity field.

`NotificationsView` now renders the owner-backed grouped inbox with:

- an exact unread-count badge;
- SSR bootstrap loading plus explicit empty and unavailable states;
- bounded group-summary and exact-group item pagination;
- one expanded group at a time;
- fresh open authorization before browser navigation;
- bounded mark-read, mark-unread, and archive actions;
- authoritative refresh after every mutation instead of optimistic count changes;
- automatic auth/session and tenant bootstrap refresh without polling;
- in-memory page deduplication without local storage or a shadow inbox.

`NotificationsView` renders the owner-backed grouped inbox without a second client-side
inbox authority. One group action intentionally applies at most 64 eligible owner rows.
When more rows remain, the UI reports that the caller should repeat the action after the
authoritative refresh. `NotificationsView` automatically reloads the grouped bootstrap when
the reactive token or tenant changes. The auth generation owns a fresh workspace resource; the manual refresh nonce
reloads it within that generation, and one resolved context is reused
for exact unread count plus the first bounded summary page.

The unread count, grouped summaries, exact-group item pages, fresh open authorization,
and grouped state commands use compile-profile-selected transport facades:

- SSR and hydrate builds select the native server functions;
- CSR and headless builds select the module-owned GraphQL queries through
  `rustok-graphql`;
- the existing no-context UI functions remain compatibility wrappers that resolve current
  token and tenant transport credentials before calling the selected facade;
- explicit-context selected functions remain available to headless consumers;
- `current_notification_storefront_transport_context` is the reactive no-prop UI resolver for
  current token and tenant transport credentials;
- raw native read, open, and group-state functions remain available with explicit
  `_native` names;
- grouped writes carry one caller-supplied bounded idempotency key through either path;
- neither transport request accepts tenant, recipient, or user identity;
- transport selection is compile-profile based and does not attempt cross-path fallback.

The owner GraphQL schema exposes `notificationInboxUnreadCount`,
`notificationInboxGroupSummaries`, `notificationInboxGroupItems`,
`notificationInboxAuthorizeOpen`, and the mutation
`notificationInboxApplyGroupState`. Manifest-generated schema composition invokes
`graphql::attach_schema_data`, which reuses the host database, materialized
`NotificationSourceRegistry`, existing `NotificationRecipientPolicyRuntime`, and
`NotificationInboxStorefrontPort`. It does not create a parallel inbox service, registry,
policy, or direct storefront database query.

Grouped GraphQL reads preserve the same owner semantics as native reads:

- authenticated human-user and matching-tenant admission occurs before module access;
- tenant and recipient scope are derived from authenticated request context;
- `PortContext` carries the canonical user actor, storefront channel, effective locale,
  claims, correlation identity, and a five-second read deadline;
- cursors and limits remain owner-bounded;
- current recipient policy and source target authorization are rechecked by the owner;
- missing or suppressed groups remain non-oracular;
- UUIDs and timestamps cross the GraphQL wire as strings, state and priority as enums,
  and bounded template data as ordered key/value fields rather than arbitrary JSON;
- unavailable and invariant failures use stable sanitized public envelopes.

Fresh GraphQL open authorization accepts only one bounded non-nil notification UUID after
human-user, tenant, and module admission. The owner port then rechecks notification
ownership, current recipient policy, and current source target authorization. The GraphQL
wire returns a typed `ALLOWED` or `UNAVAILABLE` decision. A route is present only for
`ALLOWED`, and it is the bounded owner route returned by the source provider. Missing, foreign, suppressed, or no-longer-openable notifications all return the same
`UNAVAILABLE` decision rather than an existence oracle. The storefront rejects an
`ALLOWED` response that omits its route and navigates only after the selected authorization
function returns `Allowed`.

`NotificationNavigation` is a module-owned no-prop header action registered through the
storefront manifest. It builds the localized inbox route through
`UiRouteContext::module_route_base("notifications")`, reads the exact owner unread count,
and displays the exported `NotificationUnreadBadge` only when the count is non-zero. A
zero count still leaves the localized Notifications link available. Missing human-user
authentication, tenant mismatch, disabled module state, and transport failures hide this
best-effort action without breaking the application header.

The navigation unread-count read and grouped inbox reads have native/GraphQL profile
parity. Fresh notification open authorization and group-state commands now share the same
compile-profile selection rule without fallback. The GraphQL mutation requires a typed action,
one bounded group key, bounded cursor/limit inputs, and a caller-supplied idempotency key;
the owner port still enforces write deadline and idempotency admission before database access.

Public entry points include `NotificationsView`, `NotificationNavigation`,
`NotificationUnreadBadge`, the reactive current transport-context resolver, compatibility
read/open functions, explicit-context selected read/open/group-state functions, raw native
functions, and the serializable storefront request/page models exported from the crate root.

## Auth scope isolation

The Leptos inbox and header navigation mount only for a verified authenticated
Auth UI generation. A generation change retires the mounted projection and
its feedback, cursors, pending controls and unread count. Each workspace uses
one captured transport context; queued operations and late responses are
checked against the mounted generation before dispatch and before updating
state or opening a route. The two-step bootstrap checks the scope between
reads. All five private native server functions use Auth UI's
`AuthorizedBrowserClient`; GraphQL retains the explicit captured token and
tenant. This is a client projection fence, not cancellation of an already
sent request or replacement for server authorization. Mounted browser,
hydration and dual-profile compilation verification remain pending.

## Documentation
- [CRATE_API.md](CRATE_API.md)
