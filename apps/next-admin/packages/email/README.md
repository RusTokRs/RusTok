# @rustok/email-admin

Next.js admin UI package for platform email delivery and SMTP configuration.

## Responsibilities

- Exposes the email settings dashboard page and form for `apps/next-admin`.
- Communicates directly with the RusToK GraphQL API via typed queries (`platformSettings(category: "email")`) and mutations (`updatePlatformSettings`).
- Provides non-secret tenant configuration controls for email dispatch, sender, reset URL, SMTP host, port and username. Saved tenant settings are not active SMTP configuration; credentials remain deployment-owned. Corrupt API responses and unsuccessful mutations are errors, not successful saves.
- Registers navigation items under Platform Settings with admin role access guards.
