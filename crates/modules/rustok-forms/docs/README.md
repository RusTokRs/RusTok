# Documentation of the `rustok-forms` module

`rustok-forms` is a platform module for form submission intake, abuse controls, and lead triage in RusToK.

## Purpose

- Provide high-throughput, abuse-protected form intake endpoints (`POST /api/forms/{form_id}/submit` JSON and `POST /api/forms/{form_id}/submit/form` URL-encoded).
- Store submissions in append-only storage with tenant isolation, IP hashing, and honeypot spam detection.
- Support optional transactional email notifications to operators.
- Provide a triage inbox for reviewing submissions through module-owned admin and GraphQL endpoints.

## Scope

- Own the form submission schema (`form_submissions`), intake validation, rate limits, and spam classification.
- Support Page Builder and storefront forms pointing to canonical action URLs.
- Expose typed triage transitions (`new -> read|handled|spam`).
- Delegate optional email sending through `rustok-email-ports` after persisting a non-spam submission.

## Persistence

The router installs a table source once. Axum and GraphQL bind a fresh
submission table for each operation. Intake, rate checks, inbox queries,
conditional state changes and post-write reads use that table. A concurrent
change returns a conflict. A foreign submission is indistinguishable from a
missing one. Notification inherits the committed record's storage binding.
See the [native service migration](../CRATE_API.md#native-service-migration).

## Integration

- Integration with `rustok-page-builder` via standard `actionUrl` contract.
- Uses a host-supplied `EmailDeliveryPort` with an operator-configured recipient; no direct SMTP dependency.
- Transport facade exposing REST endpoints in Axum and GraphQL schemas.

## Verification

- `cargo xtask module validate forms`
- Unit and integration tests in `crates/modules/rustok-forms/tests`
- Verification of intake boundaries, abuse limits, and email dispatch hooks.

## Related Documents

- [Implementation plan](./implementation-plan.md)
- [Crate README](../README.md)
- [Crate API Reference](../CRATE_API.md)
- [Central Registry](../../../../docs/modules/registry.md)
