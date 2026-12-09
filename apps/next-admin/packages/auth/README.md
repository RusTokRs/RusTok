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

User role editors delegate assignment to RBAC. They display the persisted
tenant role catalog without built-in fallbacks; profile metadata can still be
edited when the catalog is unavailable. The table action fixes the target user and carries the dashboard tenant and
session into the assignment. Both assignment forms hold the selected role UUID
rather than re-resolving a slug when the operator submits.
