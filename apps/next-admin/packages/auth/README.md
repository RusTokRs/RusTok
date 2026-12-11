# Auth Admin (Next.js)

Auth owns the sign-in, registration, verification, recovery, profile, user
management and OAuth-app UI in this package. The dashboard mounts routes,
injects the shared session scope and GraphQL executor, and imports
`@rustok/auth-admin/register` for navigation. The app retains session
infrastructure, shell composition and route-level admission.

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
