# Email Admin (Leptos)

This package owns the read-only Email deployment configuration screen and copy.
The Email manifest registers its menu at `/modules/email`; Next.js provides the
parallel owner package. Native and GraphQL adapters read the same non-secret
Platform Settings deployment projection under resolved tenant authorization.
SMTP changes are deployment-owned and require a server restart. No tenant save
operation is exposed.
