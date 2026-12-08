# Email Admin API

- `EmailAdmin`: the Leptos page mounted from Email's admin UI manifest.
- `admin/email-settings`: native read admitted with the resolved tenant and
  `settings:read`.
- `admin/save-email-settings`: native write admitted with the resolved tenant,
  `settings:manage`, and the settings revision observed by the caller.

The server publishes `SharedEmailAdminSettings`. Its Platform Settings
implementation owns storage and redaction. The module UI chooses the host's
native or GraphQL path before a request and never retries a write across
transports.
