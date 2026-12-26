# Email Admin API

- `EmailAdmin`: the Leptos page mounted from Email's admin UI manifest.
- `admin/email-settings`: native read admitted with the resolved tenant and
  `settings:read`.
- `emailAdminSettings`: typed GraphQL read under the same tenant permission.

The server publishes one credential-free `EmailAdminSettingsSnapshot` per runtime.
Request adapters authorize access before returning that snapshot. Both transports return the current process
configuration at revision zero. Changing SMTP configuration requires an
update to deployment configuration and a server restart.
