# apps/next-admin/packages/email / CRATE_API

## Purpose

`@rustok/email-admin` (`apps/next-admin/packages/email`) is the Next.js administration UI package for platform email transport and delivery configuration. It provides administrative controls for managing global email delivery switches, sender identity, password reset URL templates, and non-secret SMTP connection parameters in the Next.js admin dashboard.

## Architecture & Responsibilities

- **Module Registration:** Registers the email settings module with the host admin registry via `registerAdminModule` and supplies structured navigation items (`emailNavItems`) under Platform Settings with `admin` role access guards and keyboard shortcut `['e', 'm']`.
- **Settings Workspace:** Exposes `EmailSettingsPage` / `EmailSettingsAdminPage` and `EmailSettingsForm` for reviewing and modifying non-secret SMTP parameters, delivery toggles, and base URL configurations with feedback only after an acknowledged save.
- **Dynamic Configuration Storage:** Integrates directly with the platform settings store via typed GraphQL queries (`platformSettings(category: "email")`) and mutations (`updatePlatformSettings(input: { category: "email", settings: "...", expectedSchemaVersion })`) without intermediate server proxies.
- **Response Validation:** Missing individual fields in historical partial documents use form defaults; invalid JSON, field types, category, revision or failed mutation is rejected. The nested deployment SMTP document is decoded explicitly.

## Public Surface

- `emailNavItems`: Sidebar navigation metadata (`title: 'Platform Settings'`, `items: [{ title: 'Email', url: '/dashboard/email', shortcut: ['e', 'm'] }]`, `access: { role: 'admin' }`).
- `EmailSettingsPage` / `EmailSettingsAdminPage`: Server-rendered email configuration container page.
- `EmailSettingsForm`: Interactive form component managing SMTP and delivery parameters.
- `DEFAULT_EMAIL_SETTINGS`: Canonical default configuration fallback object (`enabled: false`, `provider: 'smtp'`, `from: 'noreply@example.com'`, `resetBaseUrl: 'https://example.com'`, `smtpPort: 587`).
- `PLATFORM_SETTINGS_QUERY`, `UPDATE_PLATFORM_SETTINGS_MUTATION`: Exported GraphQL query and mutation documents.
- `getEmailSettings(opts)`: Returns `EmailSettingsSnapshot { settings, schemaVersion }` after parsing the persisted category.
- `updateEmailSettings(settings, expectedSchemaVersion, opts)`: Performs a compare-and-swap update and returns the persisted settings with their new revision.
- `EmailSettings`, `EmailSettingsInput`, `GqlOpts`: TypeScript type definitions.

## Invariants & Guarantees

1. **GraphQL Contract Hygiene:** All operations execute through the canonical platform settings contract with category `'email'`.
2. **Safe Responses:** Invalid JSON, revision, field types, wrong category, and unsuccessful writes are never replaced with a fabricated successful snapshot.
3. **Admin Guard:** Navigation and access strictly require the `admin` role (`access: { role: 'admin' }`).
4. **Credential Security:** No SMTP password is accepted or returned through tenant settings. The form sends an explicit non-secret document; deployment credentials remain outside tenant JSON. Saved tenant values do not configure the active transport.
5. **Optimistic Concurrency:** The form submits the revision it read and advances to the returned revision after a successful write. A stale writer must re-read rather than overwrite another operator's update.
6. **Parity with Leptos Admin:** Email configuration capabilities and fields maintain functional parity with `apps/admin/src/pages/email_settings.rs`.

## Dependencies & Boundaries

- **Host Interface:** Depends on React 19, `@rustok/next-fluent`, `sonner`, `@/modules/registry`, and `@/shared/ui/shadcn` design system components from `apps/next-admin`.
- **Backend API:** Communicates with `apps/server` via GraphQL endpoint (`/api/graphql`).
- **No Direct Storage Access:** Never accesses configuration files or databases directly; all changes commit through the authenticated RusToK GraphQL gateway.
