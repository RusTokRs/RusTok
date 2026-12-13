# @rustok/email-admin

Next.js admin UI for the read-only, non-secret active Email deployment
configuration. Uses the authenticated `platformSettings(category: "email")`
GraphQL query and rejects malformed responses. SMTP changes are deployment-owned
and require a server restart; the package exposes no tenant save operation.
