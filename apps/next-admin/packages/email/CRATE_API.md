# apps/next-admin/packages/email / CRATE_API

## Purpose

Read-only view of active deployment Email configuration.

## Public Surface

- `emailNavItems`: registered admin navigation.
- `EmailSettingsPage` / `EmailSettingsAdminPage`: tenant/session-scoped page.
- `EmailSettingsForm`: read-only settings display.
- `EMAIL_ADMIN_SETTINGS_QUERY`, `getEmailSettings(opts)`: read the active
  deployment projection through the canonical GraphQL transport.
- `EmailSettings`, `EmailSettingsSnapshot`, `GqlOpts`: typed read contract.

Malformed snapshots and revisions other than zero fail validation.
The SMTP password never enters the display model. Deployment edits activate
after restart; tenant settings writes are rejected by the backend.
