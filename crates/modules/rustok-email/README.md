# rustok-email

## Purpose

`rustok-email` owns SMTP transport, email rendering, and email delivery contracts for RusToK.

## Responsibilities

- Provide `EmailModule` metadata for the runtime registry.
- Expose SMTP configuration and delivery abstractions.
- Keep targeted delivery-port contract tests for shared write-policy mapping, validation errors, and disabled-provider noop fallback.
- Render typed email payloads used by auth and notification flows.

## Interactions

- Depends on `rustok-core` for module contracts and `rustok-api` for shared port context/error/write-policy primitives.
- Used by `apps/server` auth lifecycle and operational notification paths.
- Module-level health intentionally reports `Degraded` because effective SMTP transport validation requires host runtime context; `apps/server` owns the concrete `email_backend` readiness check.
- Does not publish a dedicated RBAC surface.
- Any admin-facing actions that trigger email delivery are authorized in `apps/server`
  through permissions owned by the calling module, not by `rustok-email`.

## Entry points

- `EmailModule`
- `EmailService`
- `EmailConfig`
- `PasswordResetEmail`
- `PasswordResetEmailSender`
- [`EmailDeliveryPort`](ports/README.md), from `rustok-email-ports`. Template
  delivery consumers use this port; the old `TransactionalEmailSender` API
  is no longer exported.
- `EmailTemplateProvider`, `EmailTemplateError`, and `RenderedEmail` also live
  in `rustok-email-ports`. A trusted host still attaches providers to its sender.

## Known Limitations / Pending Implementation

SMTP is the current provider. The delivery port derives a stable tenant-scoped
`Message-ID` from the idempotency key for correlation; SMTP does not guarantee
deduplication from this header. Explicit SMTP 4xx refusals are retryable, 5xx
refusals are terminal, and ambiguous transport errors remain nonretryable. Durable delivery and restart recovery for the
first Notifications consumer are tracked in the
[implementation plan](docs/implementation-plan.md#provider-expansion).

The default legacy Auth email path is supervised in the server process but is
not durable across restart. The optional durable recovery path is implemented
for password reset and email verification; production acceptance remains open. Both Email admin clients expose a read-only, non-secret deployment projection;
tenant writes are rejected. The platform settings migration
`m20261213_000900_scrub_legacy_email_settings` scrubs obsolete tenant
email JSON; operators must apply it and rotate historically exposed credentials.
Server readiness probes the configured SMTP sender with the existing non-critical deadline and circuit guard, without submitting mail. Durable auth delivery remains open; SMTP runtime verification is pending.

## Docs

- [CRATE_API.md](CRATE_API.md)
- [Module docs](./docs/README.md)
- [Platform docs index](../../../docs/index.md)

## Administration UI

Email owns the [Leptos admin package](admin/README.md) and the Next.js Email
package. Both clients use the typed `emailAdminSettings` operation or its
native counterpart under the scoped `settings:read` permission. The host
projects active deployment configuration without reading a tenant settings
row. Legacy Platform Settings reads serialize the same safe projection.

SMTP submission on port 587 requires STARTTLS. Port 465 and other ports retain
implicit TLS; plaintext fallback is never permitted. All SMTP exchanges have a
30-second ceiling, independent of the delivery port's potentially shorter
caller deadline. Expiry during an exchange is an unknown acceptance outcome,
not permission to retry. Loopback regression sources are unrun.

The legacy Auth recovery admission is bounded to five seconds before dispatch.
A timeout fails closed without calling SMTP. The candidate Auth-owned durable intent and recovery path is selectable by an
explicit deployment switch (off by default). Shared Events/TLS SMTP fault and
separate-process acceptance-loss and supervised owner-worker harnesses are
source-authored but unrun. The SMTP exchange is bounded by both original
expiry and the owner attempt horizon; ambiguous effects remain quarantined.
Production selection requires the selected Events runtime and fleet acceptance gates in
[the implementation plan](docs/implementation-plan.md).
