# Email Admin API

- `EmailAdmin`: the Leptos page mounted from Email's admin UI manifest.
- `admin/email-settings`: native read admitted with the resolved tenant and
  `settings:read`.

The server publishes `SharedEmailAdminSettings` as a read-only port for the active
deployment projection. The module UI selects native or GraphQL before a request.
There is no tenant write operation for deployment-owned SMTP configuration.
