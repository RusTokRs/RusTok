# rustok-email / CRATE_API

## Public Modules
`config`, `error`, `module`, `ports`, `service`, `template`.

## Platform Capability Bindings
- **Core Module Registration**: Exposes `EmailModule` implementing `RusToKModule` (slug `"email"`, kind `ModuleKind::Core`) and `MigrationSource`.
- **Email Service & Transport**:
  - `EmailService` (`Disabled`, `Smtp`) providing transactional and template-based email delivery.
  - `EmailConfig` and `SmtpConfig` parsed from environment or configuration profiles.
  - `SmtpEmailSender` and the narrow `PasswordResetEmailSender` trait.
- **Template Rendering**:
  - Email owns transport and may render local templates with Tera. A template author need not use Tera.
- **Public delivery contract** (import from [`rustok-email-ports`](ports/README.md), not this crate):
  - `EmailDeliveryPort` (`send_transactional_email`)
  - `require_email_delivery_policy` enforcing write semantics, deadlines, and idempotency keys.
  - `EmailDeliveryRequest`, `EmailDeliveryReceipt`, `EmailProviderMode`.
  - `EmailTemplateProvider`, `EmailTemplateError`, and `RenderedEmail` (subject, text and HTML).
    Template authors depend only on the ports package; hosts attach providers explicitly.

## Domain Collaborations
- **Core Platform**: Integrates with `rustok-core` module system and `rustok-api` port context, call policies, and error types.
- **Workflow & Auth**: Consumes transactional delivery requests for authentication password resets, account verification, and notification delivery.

## Primary Public Types and Signatures
- `pub struct EmailModule`
- `pub enum EmailService`
- `EmailService::from_config_with_ca` constructs an SMTP service with an additional trusted PEM CA and the configured relay hostname.
- `SmtpEmailSender::check_connection` uses the configured SMTP connection and NOOP without submitting mail. Callers must bound the probe deadline; failures expose no raw relay reply.
- `pub trait EmailDeliveryPort`
- `pub struct EmailDeliveryRequest`
- `pub struct EmailDeliveryReceipt`
- `pub enum EmailProviderMode`
- `pub struct EmailConfig`
- `pub struct SmtpConfig`
- `pub trait EmailTemplateProvider`
- `ForumMentionEmailTemplate` provides `FORUM_MENTION_EMAIL_TEMPLATE_ID`.
  Its only input is `inbox_url`, an HTTPS link to the authenticated inbox.
- `pub struct RenderedEmail`
- `pub enum EmailError`

## Dependencies on Other RusToK Crates
- `rustok-core`
- `rustok-api`

## Common AI Mistakes
- Using wildcard re-exports instead of explicit named imports.
- Calling raw SMTP transport functions directly without going through `EmailDeliveryPort` or `EmailService`.
- Omitting deadline or idempotency key requirements on delivery port contexts.
- Ignoring recipient validation and allowing control characters (`\r`, `\n`) that enable header injection.

## Minimum Contract Set

### Input DTOs/Commands
- `EmailDeliveryRequest` (`template_id`, `locale`, `to`, `vars`)
- `EmailConfig` (`smtp`, `from_address`, `from_name`)
- `SmtpConfig` (`host`, `port`, `username`, `password`); port 587 requires STARTTLS, while 465 and custom ports preserve implicit TLS. No plaintext fallback.

### Domain Invariants
- Recipient validation: Recipient addresses must be valid RFC-compliant emails without carriage returns or line feeds to prevent CRLF injection.
- Required deadline & idempotency: Transactional email delivery requires write policy semantics with non-empty idempotency key and explicit deadline. The SMTP adapter applies the remaining budget after message preparation and an independent 30-second exchange ceiling, also covering legacy senders. The caller owns durable admission for the key and recovery of ambiguous attempts.
- Safe disabled fallback: When email transport is disabled (`EmailService::Disabled`), delivery port calls succeed gracefully returning `EmailProviderMode::DisabledNoop` without panicking.
- Template resolution: Template rendering validates that both HTML/text components and requested localization exist before attempting transmission.
- Debug rendering of delivery requests redacts the mailbox and template variables.

### Events / Outbox Side Effects
- Successful or failed transactional deliveries emit structured telemetry log events; future outbox integration records delivery outcomes.

### Errors / Failure Codes
- `EmailError` variants: `Disabled`, `Template`, `InvalidAddress`, `Build`, `SmtpConfig`, `SmtpTemporaryRefusal`, `SmtpPermanentRefusal`, `Send`.
- `email.deadline_before_send` is retryable because SMTP dispatch has not begun. `email.smtp_outcome_unknown` is a nonretryable conflict. It covers ambiguous SMTP transport errors and expiration during the exchange, with a stable message suitable for diagnostics. `email.smtp_temporary_refusal` reports an explicit SMTP 4xx refusal and is retryable; `email.smtp_permanent_refusal` reports an explicit 5xx refusal and is terminal. These codes never contain recipient addresses or raw SMTP replies. A caller may retry only after durable admission and fresh policy checks, not merely because an arbitrary port error is marked retryable.

`EmailService::send_transactional_email_with_admission` uses the same port
validation, template preparation, correlation and SMTP path as
`EmailDeliveryPort`. A trusted awaited callback runs after preparation and
before SMTP; its time counts against the original port deadline. The ordinary
port delegates with an empty admission callback. Deadline before send and
SMTP timeout remain distinct; no external delivery is permitted in the callback.
