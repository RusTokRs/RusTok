# Email Admin (Leptos)

This package owns the read-only Email deployment configuration screen and copy.
The Email manifest registers its menu at `/modules/email`; Next.js provides the
parallel owner package. The native adapter and `emailAdminSettings` GraphQL
query read the same typed deployment projection under resolved tenant
authorization. Both return revision zero and omit credential fields.
SMTP changes are deployment-owned and require a server restart. No tenant save
operation is exposed.
