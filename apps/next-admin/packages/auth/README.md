# Auth Admin (Next.js)

Auth owns the sign-in, registration, verification, recovery, profile, user
management and OAuth-app UI in this package. The dashboard mounts routes,
injects the shared session scope and GraphQL executor, and imports
`@rustok/auth-admin/register` for navigation. The app retains session
infrastructure, shell composition and route-level admission.
