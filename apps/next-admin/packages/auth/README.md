# Auth Admin (Next.js)

Auth owns the sign-in, registration, verification, recovery, profile, user
management and OAuth-app UI in this package. The dashboard mounts routes,
injects the shared session scope and GraphQL executor, and imports
`@rustok/auth-admin/register` for navigation. The app retains session
infrastructure, shell composition and route-level admission.

The sign-in page loads the public login options on the server without
session cookies. It renders the tenant field only for manual selection.
Fixed sites submit the host-provided slug with the credentials. If lookup
fails, reload to retry before entering credentials.

On **App Connections**, the host-only signing panel shows the observed access
signer and lets an operator check one verification key. The server must
confirm readiness for the same generation and key before the panel displays
arguments for the local Auth activation command. Only on an explicitly enabled isolated dev host can a host manager request activation. It never accepts host credentials or infers success from preflight. It
uses the signed dashboard session's existing GraphQL gateway and the operator
authority supplied by trusted ingress.

Public `/accept-invite?token=…&tenant=…` links use the same one-time Auth owner
operation as Leptos Admin. The host relays only the public request and returns
an exact success acknowledgement, not the mailbox, role or cookies. A rejected
link or unknown outcome closes the form and removes the matching token from the
browser URL where possible. An input or rate-limit refusal can be corrected
manually. Invitation acceptance does not sign in or change the current session.

The Users entry point, dashboard link and page share a tenant/session-bound
directory decision from `me.can`. The Auth module must be enabled, and the
operator must be able to list or create users. The page never loads the
directory for a create-only operator; it offers user creation and default
Customer invitations without listing either users or invitations.
Pending, unavailable and denied observations do not mount either operation.
The default command creates an active Customer without an explicit role or
status. An operator with `users:manage` can choose a status and roles from `userRoleChoices`
without a target user. The form sends the chosen UUID and slug together to
`createUser`. It binds every call to the original dashboard tenant/session
and clears the password on submission. The owner checks live write authority
and the client verifies the receipt's user ID, email, role and status.
A missing or mismatched receipt never triggers a retry. The operator checks
the directory before trying again, or asks someone with list access to check.

On **Users → Invitations**, `users:list` can read the paginated tenant ledger,
`users:create` can issue a default Customer link without reading the ledger,
and `users:manage` can also request explicit roles and revoke. The shared
`DataTableShell` uses the owner-supplied cursor; navigating this grid does
not change the users table's URL or pagination. A status filter restarts
the journal from its first server page. Searching by invitee email sends
a literal, case-insensitive fragment with the current status filter and
either or both inclusive UTC issuance dates. Applying changed filters
restarts the cursor. Filter values stay in scope-bound UI state, not in
the browser URL. Only managers
opening the issue form read the Auth owner's `inviteRoleChoices`. An explicit
choice sends the exact UUID and slug to `issueUserInvite`; an unavailable
explicit choice never falls back to Customer. Malformed choices, duplicate
identities or slugs, and an explicit Customer row reject the entire list.
A deliberate default invitation remains available to a permitted operator.
The owner applies live policy
in the write transaction. The owner returns Issued, Used, Expired or Revoked
from the tenant ledger and its consumption evidence. Refresh reads a new
snapshot; only an Issued row offers revocation. The dates column shows
issuance, expiry and the recorded use/revocation times in localized UTC,
without guessing missing dates. Issued is not a guarantee
that the link will still pass current policy checks.

All invitation operations use the shared no-cache dashboard GraphQL gateway
and the original tenant/session. Changing the verified scope or capabilities
discards the panel's drafts and any displayed link. Only a matching issuance
receipt reveals the one-time link, and only a matching revocation receipt
confirms revocation. After a response or uncertain outcome, the panel re-reads
the ledger if permitted. It never retries a write or recovers a lost token
from the ledger. A create-only operator asks someone with list access to
check before issuing another invitation. The app does not send email.

The Users table and profile use the same RBAC role-assignment dialog.
The dashboard's tenant/session-bound owner hint controls whether either
entry point appears. An unavailable or negative hint leaves assignment
unavailable; it does not block profile metadata editing. The dialog loads
the server-filtered choices only for the selected user, and does not fall back
to the tenant catalog. Both entry points pin
the target user, selected role UUID and slug, and dashboard session.
Role assignment is a separate action from saving a profile name. After a
matching owner receipt, the table re-fetches its current query and the
profile updates the displayed role.

The Users table filters by full role slug, including custom roles. The route's
`role` search parameter goes to `UsersFilter.roleSlug`. The owner matches
any persisted membership in the routed tenant; the displayed primary role
may differ. Status filtering supports Active, Inactive and Banned; invitations
are not a user status. The table uses the server page and total without local
filtering or sorting. The page size passed to the server and the pager is
bounded to 100.

The sign-in and registration routes import the dedicated
`@rustok/auth-admin/sign-in` and `@rustok/auth-admin/sign-up` entries. These
server entries load their messages through Next Fluent and are not exported by
the browser-safe `@rustok/auth-admin` entry.
