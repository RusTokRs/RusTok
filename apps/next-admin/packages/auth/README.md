# Auth Admin (Next.js)

Auth owns the sign-in, registration, verification, recovery, profile, user
management and OAuth-app UI in this package. The dashboard mounts routes,
injects the shared session scope and GraphQL executor, and imports
`@rustok/auth-admin/register` for navigation. The app retains session
infrastructure, shell composition and route-level admission.

Public `/accept-invite?token=…&tenant=…` links use the same one-time Auth owner
operation as Leptos Admin. The host relays only the public request and returns
an exact success acknowledgement, not the mailbox, role or cookies. A rejected
link or unknown outcome closes the form and removes the matching token from the
browser URL where possible. An input or rate-limit refusal can be corrected
manually. Invitation acceptance does not sign in or change the current session.
