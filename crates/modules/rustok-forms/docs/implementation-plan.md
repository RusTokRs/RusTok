# Implementation plan for `rustok-forms`

## Current state

The `rustok-forms` module implements form intake endpoints, spam filtering (honeypot, payload limits, IP rate limits), transactional email notifications, and an administrative submission triage inbox.

The REST and GraphQL adapters now use bound storage for the entire
submission lifecycle. Regression sources cover shared-database isolation,
competition for the final intake slot and stale triage. Execution against
SQLite and PostgreSQL remains pending.

## Scope

- Maintain intake reliability and abuse mitigation for all public form submissions.
- Support Page Builder form components and custom storefront integrations.
- Enforce tenant isolation and role-based permissions (`forms:read`, `forms:update`, `forms:manage`).

## Milestones

1. **Intake and Abuse Controls**: JSON and HTML form submission routes with rate limiting and honeypot validation.
2. **Persistence and Notification Wiring**: Store submissions in Forms and optionally send email after the write succeeds.
3. **Admin and Triage Integration**: Administrative inbox operations and GraphQL endpoints for lead management.

## Verification

- `cargo xtask module validate forms`
- Run local unit tests: `cargo test -p rustok-forms`

## Update Rules

- Keep this implementation plan synchronized with architectural decisions and owner contracts.
- Document additions to form fields, intake protocols, or rate-limiting strategies before changing contracts.
