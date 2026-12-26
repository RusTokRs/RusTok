# Documentation `rustok-email`

`rustok-email` is the core email delivery module of the platform. It holds SMTP transport,
typed email rendering and delivery helpers for auth and operational notification flows.

Delivery uses the binding from `PortContext`. The platform derives the
delivery UUID from the original namespace, binding and caller's key in
the same order on retries.

## Purpose

- publish the canonical runtime entry type `EmailModule`;
- keep SMTP transport and email rendering outside the host layer;
- provide the platform with a unified delivery contract for typed email payloads.

## Scope

- SMTP configuration and sender wiring at the module level;
- typed rendering contract for password reset and adjacent email flows;
- `rustok-email-ports` exposes the delivery and template traits without SMTP or Tera. Template providers are attached by the trusted host.
- `ForumMentionEmailTemplate` renders generic Russian and English text and HTML.
  It requires an HTTPS inbox link from the host and uses English for unsupported
  locales. The rendered email includes no Forum title, body or actor identity;
- delivery abstractions and email-related error model on the shared `rustok_api::PortContext`/`PortError` + `PortCallPolicy::write()` baseline;
- The delivery port derives an opaque, stable SMTP `Message-ID` from the tenant
  and write idempotency key; it is independent of correlation IDs and does not
  guarantee relay deduplication or authorize replay after an ambiguous outcome.
- SMTP delivery applies the remaining request deadline after message preparation.
  Explicit 4xx refusals return `email.smtp_temporary_refusal` (retryable),
  explicit 5xx refusals return `email.smtp_permanent_refusal` (terminal), and
  an unknown SMTP outcome is nonretryable and requires caller reconciliation;
- targeted contract tests for policy mapping, typed validation and disabled-provider noop fallback are located in `src/ports.rs`.
- no own RBAC vocabulary or UI surface.

## Integration

- depends on `rustok-core` and shared libraries;
- used by `apps/server` for auth lifecycle and operational notification path;
- module-level `health()` returns `Degraded` because effective SMTP transport can only be verified with host runtime context; the specific check is in `apps/server` as an `email_backend` readiness check;
- does not publish its own UI and remains `ui_classification = "capability_only"`;
- any admin-facing actions that trigger email sending are authorized in the calling module, not in `rustok-email`.

## Verification

- `cargo xtask module validate email`
- `cargo xtask module test email`
- `cargo test -p rustok-email ports::tests` for targeted delivery-port contract tests;
- targeted host tests for auth/email delivery flows when changing runtime wiring

## Related documents

- [README crate](../README.md)
- [Implementation plan](./implementation-plan.md)
- [Manifest layer contract](../../../../docs/modules/manifest.md)
