# rustok-auth-admin

For full public interface and operational contract definitions, see [CRATE_API.md](CRATE_API.md).

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI adapter package for the `rustok-auth` module.

The Auth manifest supplies shell links and localized breadcrumb labels for
Users, OAuth Connections, Profile and Security. The host mounts the pages
at their existing routes and filters the links by module availability and
shell audience. Route and transport authorization are unchanged.

The login form waits for the host's tenant selection. It asks for a slug
only in manual mode. Embedded rendering uses the admitted request. The
standalone form handler resolves the selection again before sign-in and
ignores submitted slugs for a fixed installation. If selection fails the
form shows a localized retry message.

## Responsibilities

- Exposes authentication and user-management admin pages used by `apps/admin`.
- Consumes the shared Auth-owned [`rustok-auth-ui`](../ui/README.md) lifecycle; it does not own a second provider.
- Keeps auth-specific UI, view models, transport DTOs, and translation lookup inside the module package.
- Participates in manifest-driven admin UI composition through `rustok-module.toml`.
- Keeps the admin surface in FFA shape: Leptos-free `core.rs`, module-owned `transport/` facade, and explicit `ui/leptos.rs` render adapter.
- Prepares recovery links, reset confirmations, and email-change inputs in
  Leptos-free core. Presentation trims surrounding whitespace from identifiers
  and tokens through those helpers; passwords are passed through unchanged.
- Uses the host-provided effective locale for translation lookup; it does not introduce package-local locale negotiation.

## Entry Points

- `AuthAdmin` - module root admin page component.
- `Login`, `Register`, `ResetPassword`, `Profile`, `Security`, `Users`, `UserDetails`, and `OAuthAppsPage` - re-exported page components.
- `src/core.rs` - framework-agnostic auth/user/OAuth request preparation, validation, error classification, multiline/default policy, and display fallbacks.
- `src/model.rs` - framework-neutral user and OAuth transport DTOs.
- `src/transport/` - module-owned native server-function transport facade.
- `src/ui/leptos.rs` - Leptos render/bind aggregation adapter.

## Host access-key review

On **App Connections**, an ingress-authenticated host operator can inspect
the signing generation and choose a verification key to check. Native calls
use the host request authority and the Auth owner handles; headless calls use
the same operator GraphQL observations. A tenant admin role alone does not
grant access. A positive preflight shows only the exact generation and key
arguments for the isolated development CLI. Only on an explicitly enabled isolated dev host can a host manager request activation. Refresh reads the serving replica again. No UI accepts or returns
PEM, deployment paths or host credentials.

## Interactions

- Consumed by `apps/admin` via manifest-driven routing and module registration.
- Mounted by the Leptos admin host under the auth module route segment.
- Calls server auth, user, and OAuth app endpoints through module-owned transport adapters while keeping host routing outside the package.
- Native user and OAuth server functions use `HostRuntimeContext` for DB access and the host-provided `ModuleRuntimeExtensions` handle for owner mutation runtimes; the package has no host-framework dependency.
- The user directory remounts per verified Auth generation and admits list
  responses only for the current non-secret request key. Search remains mounted
  while results reload. Directory and detail read failures display shared
  localized categories, not transport diagnostics. The read can be retried
  without resubmitting any mutation. User creation, details, invitations and
  OAuth app dialogs use shared field controls; the former local Input is removed.
  OAuth form fields are frozen during writes and after unconfirmed outcomes.
  Account creation freezes the submitted form on an unconfirmed response;
  closing it refreshes the directory when authorized. Native and GraphQL
  user-update receipts must also match an explicitly requested status.
  Native creation preserves typed owner rejection in its result; direct CSR
  creation uses shared GraphQL error metadata. Only recognized GraphQL owner
  codes with explicit rejected outcome allow another submission. Missing receipts,
  network, decode, preflight transport and internal failures remain
  unconfirmed. No error-message parsing or automatic mutation retry is used.
  User details retire the previous read revision after every submitted update
  or account-deactivation outcome; errors close the stale editor and require
  a fresh read. Name clearing uses an explicit empty string, and receipts
  verify requested name as well as identity, role and status. The legacy
  delete action is labelled deactivation, not physical erasure.
  Mounted browser and Rust compilation evidence remain pending.
- User creation and user details reject malformed role-choice responses on both
  transports. An authoritative empty list is not a failed read; an unavailable
  list never supplies a role target. Saving unrelated fields and creating a user
  with the owner's default role follow the same rules as before.
- The invitation form validates its scoped choice list on both transports.
  Duplicate or malformed choices and an explicit Customer entry make the
  list unavailable. A stale selection cannot become a default invite;
  choosing the default deliberately still omits the role target.
- The name field follows the shared Auth projection until edited. Its draft and
  feedback belong to the captured auth scope. The form allows one name save at
  a time; it does not apply a late result after navigation or a scope change.
  Only a receipt for the current actor updates the shared name in the page and
  shell. The write remains server-owned and may already have committed when a
  client discards a late response.
- Profile saves send an explicit blank name when the field is cleared. Password
  changes require a positive owner receipt before showing success. Auth keeps
  the proving session, revokes the others, and the page refreshes its session
  list on confirmation. Password and session-revocation actions share a local
  in-flight gate and discard late results from an obsolete auth scope. The
  security workspace is mounted per ready Auth generation, so password drafts,
  session selection, and feedback cannot survive a scope transition. An error
  response from password change also triggers a read-only session refresh,
  without replaying the write. Email and password inputs use shared form
  controls with associated labels, credential-specific autocomplete, and no
  initial HTML serialization of password or confirmation-token values.
  These changes still require mounted SSR/hydrate and CSR verification. Native
  profile and password requests use the tenant-slug header, require HTTP 200,
  and do not follow backend redirects.
- Email-change request and confirmation share a single pending operation and
  scope-bound form. Admin confirmation requires the proving session and does
  not sign it out. After the owner accepts the one-time token, the page clears
  the draft and checks the updated mailbox through that same session before
  reconciling the display. If the read fails, it reports a confirmed mailbox
  change but directs the user to reload rather than reuse the token.
- Password-reset confirmation distinguishes an unusable token from an
  unconfirmed write. Both outcomes retire the local draft and remove the token
  from the matching URL if the browser permits, without replay or browser cookie
  changes. The owner still revokes the target account's sessions when reset
  commits. Definitive input or rate-limit refusals can be retried manually.
  Request acceptance does not prove email delivery.
- Email verification uses the same terminal confirmation handling as password
  recovery. An unconfirmed receipt or rejected code retires the draft, without
  marking the account verified or replaying the token; the user can sign in or
  request another email. After an exact success Leptos may refresh only the
  unchanged unverified registration session in the same tenant.
- Invitation acceptance uses the same public route and outcomes as Next
  Admin. It requires a positive Auth owner receipt, never signs in or changes
  the browser session, and keeps any verification step separate. Unusable
  links and unconfirmed writes retire the local token and password drafts.
- The hydrated sign-in and registration forms admit one submission at a time,
  ignore results after unmount, and clear the password draft after completion.
  They distinguish denial, rate limit, and unconfirmed session establishment.
  Verification after sign-in or registration uses the confirmed provider
  projection, not the submitted email in the URL.
- The user directory filters by exact role slug, including custom roles.
  The GraphQL filter is `UsersFilter.roleSlug`; native and GraphQL both use
  the RBAC-owned persisted membership query before paging. The column still
  shows the primary role and does not discard users whose other membership matched.
  The native list and profile resolve the displayed role through the same
  RBAC projection as GraphQL. A native list page loads role labels in one
  batch; lookups never apply local role precedence or grant permissions.
  The directory queries only Active, Inactive and Banned account statuses.
  Name/email search is a literal substring, so SQL wildcard characters are
  treated as text. The native and GraphQL paths order pages by creation time,
  then user ID. The grid renders the returned page and count unchanged, and
  requests a new server page when the operator changes filters or page size.
- The Users shell link and direct route use effective `users:list` or
  `users:create`, including the implication from `users:manage`, not a role
  label. A create-only operator mounts the default Customer form without
  loading the directory or invitation ledger. Creation pins the tenant and
  session from the observed Auth credential independently of listing; the
  parsed claims do not grant authority. Both write transports still
  authenticate and recheck the permission and tenant before applying changes.
- Invitation controls on **Users** follow the server grants independently.
  With `users:list` the ledger is read-only; `users:create` allows a default
  Customer link without loading the ledger; `users:manage` adds explicit
  role selection and revocation. The invitation form reads advisory
  non-default roles from the Auth owner's `inviteRoleChoices` query (or
  native `admin/invite-role-choices`) for the current tenant and session.
  The list excludes roles carrying artifact grants, even for their
  administrators, and cannot widen either the admitted or live permission
  set. Loading it does not create roles or issue invitations. The default
  Customer request omits the role and remains available without the list.
  An explicit selection carries the exact UUID and slug; the owner rechecks
  it against the locked role during issuance. Read, issue and revoke use the observed
  tenant/session; update the Leptos server and client together because the
  native functions now require this scope. A session/tenant change discards
  drafts, old rows and one-time links. An unconfirmed write never exposes a
  link or retries automatically. Leptos checks ledger rows and issuance
  receipts before rendering them. Both hosts match revocation receipts to
  the selected invitation and require it to remain unused. Both admin hosts
  offer the same list, issuance and revocation controls. Revocation requires a
  separate confirmation naming the recipient. A changed session, tenant or
  ledger page invalidates the selection; no other write starts while the
  confirmation or its request is active. The server reports Used, Expired,
  Issued and Revoked; only an Issued row offers revocation. The shared Rust DataGrid
  displays one cursor page at a time. Status, literal email substring, and
  either or both inclusive UTC issuance dates filter the server result
  before pagination. Applying changed filters resets the cursor. The controls
  are independent of the Users grid and keep filter values out of the URL.
  Refresh returns to the first page of the selected filters without polling. The dates column shows
  issuance, expiry, and recorded use/revocation in localized UTC. Issued is
  not a guarantee of acceptance.
- The Leptos creation dialog reads server-eligible explicit roles through
  `userRoleChoices` without a target UUID (GraphQL) or the same Auth owner
  port (native). The advisory read requires `users:manage` and checks the
  request and live operator authority, persisted role grants and artifact
  delegation. It does not seed roles. A denied, failed or empty projection
  does not block requesting an active Customer via the default selection
  with `users:create`. This default omits the explicit role target. Explicit
  choices carry both UUID and slug and the creation write rechecks authority
  under the transaction. The form holds its original tenant/session, clears
  the password on submission and requires a matching account receipt.
- The user profile shows **Role history** only after the original direct
  session receives the RBAC history capability and the host supplies an
  available journal route. The link seeds the verified user UUID, not a
  credential or authorization decision; the journal rechecks both
  `logs:list` and `users:manage` before returning history.
- User details ask the owner for role choices for the exact user UUID. The list
  is advisory, including eligible custom roles, and the write rechecks policy.
  Loading role choices requires `users:manage`; a denied or unavailable
  lookup never prevents profile-only changes. Selecting “Keep current role”
  omits the role field. The server validates the chosen ID and slug together;
  stale selections cannot redirect the update to a replacement role.
  If a write including a role change is not confirmed, the editor clears the
  role selection and refreshes the read-only choices without replaying the
  write or discarding other fields. The operator must choose a role again
  or explicitly keep the current role before saving.
  Role choices, profile saves and deletion confirmations keep the tenant and
  session from the user observation. Native dispatch compares the routed tenant
  UUID and authenticated session; standalone GraphQL checks the original tenant
  route and bearer session before sending. The page ignores late responses to
  a draft that no longer belongs to the viewed user. An update without the
  matching user and requested role, or an unconfirmed deletion, is not success.
- The fast boundary contract is `npm run verify:auth:admin-boundary`.
- The active-session list checks that the first row is the current lineage
  and that session IDs are unique. It requests up to 51 rows, displays at most
  50, and offers the next page only when the extra row proves there are more.
  Current-session context repeats on every page. Refresh returns to the first
  page; it also recovers a cursor whose row has been purged. An inconsistent list
  does not enable revocation. Deploy the owner before the updated admin UI.
- Session details show sign-in, the last recorded credential refresh, and expiry
  as full UTC dates and times. The recorded client string is expandable and is
  not a verified device name. The current-session badge is not a presence signal.
- The security page matches Next Admin: bulk revocation ends other sessions and
  preserves the current one. The account menu is the separate action for signing
  out of the current session. A confirmed zero count means there were no other
  active sessions to end. Single and bulk actions use one local in-flight gate
  and suppress results from a superseded auth scope. The session list is read
  again after confirmation or an uncertain result, without retrying the mutation
  or treating a list read as proof of that mutation. Old results do not enable
  controls for a newer observation. Other tabs and already-sent requests are not
  serialized by the local gate.

## Known limitations / pending implementation

The Auth profile saves the account name and uses a separate confirmed email-change flow.
Submitted email-change passwords and proofs are cleared before dispatch. On
a missing receipt, both admin clients re-read the current actor's mailbox
without inferring confirmation or retrying the write. Leptos blocks further
email changes when that read fails; Next Admin retires the profile projection
and reloads it. Public registration verification retains its revision-bound
idempotent server contract; a successful resend request reopens empty manual
token entry after a terminal unsuccessful attempt.
The admin interface language remains a host preference. Public avatar and preferred
locale belong to [Profiles](../../rustok-profiles/docs/README.md), not Auth identity.
This screen does not edit those public fields or offer a time-zone setting,
user-configurable sign-in alerts, or a personal Auth audit export. Those controls
require owner-backed workflows before they can be exposed; existing notification
delivery is not inferred from a static status badge.

## Documentation

- See [platform docs](../../../../docs/index.md).

User details requires the effective `users:read` grant before issuing a read. The displayed result and edit/delete intents are bound to the exact requested route, ready Auth generation and observed tenant/session scope. A retained resource value from a previous route or generation cannot populate the current details page. These client checks are presentation and intent fences, not server authorization.

OAuth connections render the owner list through an SSR resource. Each mounted workspace and dialog is tied to the ready Auth generation and observed tenant/session; previous rows, drafts and revealed secrets are not reused across scope changes. Native list and mutation calls now carry the existing non-secret UserAdminScope and compare it to the authenticated request tenant/session before binding authority. GraphQL continues to use the explicit bearer/tenant. Update/revoke/rotation require matching target receipts; create rejects missing identities or a blank returned secret. Unconfirmed writes block repeat submission in the dialog; close and reconcile the owner list before retrying. No automatic retry or rollback inference.
Closing any OAuth mutation dialog invalidates the previous list and waits for reconciliation before another command can be opened. The server-rendered list is read-only in the scriptless profile; mutations still require the existing hydrated/CSR runtime.

The host access-signing panel resolves authorized signer metadata in an SSR resource without serializing bearer credentials. Without a confirmed host observation the panel remains hidden; tenant authentication does not discover host authority. A preflight belongs to a unique local attempt, observed generation, selected key and current Auth workspace. Activation consumes that exact review, and all outcomes retire every candidate until a native document reload obtains fresh owner status. Scriptless SSR displays the authorized observation and reload link, but leaves key checks and activation disabled. The server independently verifies host read/manage authority and same-origin mutation admission; the tenant client scope is only an intent/publication fence.

## Public authentication form binding

Login uses shared form fields and the shared submit button while retaining its existing
native POST action and submit interception. Registration, reset, verification/resend,
and invitation acceptance use `rustok-forms-leptos::Form` with `auto_submitting=false`:
the existing owner callback validates and sets the pending state itself. Verification
keeps one workspace value and two independent submit forms sharing one pending gate.
Interactive forms use POST markup and require hydration; no new native mutation route
is introduced. Passwords and recovery tokens are not emitted as initial HTML values;
non-password tokens use `omit_initial_value`. Existing confirmation receipts, terminal
link cleanup, session fences, request preparation and transport behavior are unchanged.
Profile, Security and user/OAuth administration remain separate integration work.
