# rustok-forms / CRATE_API

## Platform Capability Bindings
- `FormsModule` implements `rustok_core::module::RusToKModule` and `MigrationSource`.
- Declared as `ModuleKind::Optional`.
- Self-check returns `HealthStatus::Healthy`.
- Slug: `forms`.
- Module dependency: `email`.
- Permissions: `Resource::Forms` with `Action::Read`, `Action::List`, `Action::Update`, `Action::Manage`.

## Domain Collaborations
- Form submission intake, abuse controls, and lead triage inbox for content surfaces.
- Receives submissions from pages created with page-builder via public endpoints `POST /api/forms/{form_id}/submit` and `POST /api/forms/{form_id}/submit/form`.
- Optional transactional email notification via `rustok-email-ports` (`EmailDeliveryPort`). The host supplies the provider; Forms does not link or instantiate the Email engine.
## Public surface

### Module Entry Points
- `FormsModule`: Platform module implementation for form intake, migrations, GraphQL schema, REST router, and permissions.

### Native service migration

`FormsService::new` accepts a request-bound `BoundTable<FormSubmission>`
and optional notification wiring. Remove the leading project argument from
`submit`, `list` and `set_state`. The SeaORM entity projects business fields
only. Use the owner migration for the physical schema. Existing HTTP and
GraphQL clients keep their request and response shapes. HTTP rejects missing
or inconsistent storage admission with 403 before entering the service.

### Services & Constants
- `FormsService`: Domain service for submission intake, honeypot detection, rate limiting, and triage state transitions.
- `FormsNotification`: Email notification configuration for incoming submissions.
- `FORM_HONEYPOT_FIELD`: Identifier for bot trapping (`"website"`).
- `FORM_SUBMIT_RATE_LIMIT`: Rate limit threshold (`5` submissions).
- `FORM_SUBMIT_RATE_WINDOW_MINUTES`: Rate limit window (`10` minutes).
- `MAX_FORM_PAYLOAD_BYTES`: Maximum submission size (`16384` bytes / 16 KB).
- `MAX_FORM_PAYLOAD_FIELDS`: Maximum submission fields (`50` fields).

### DTOs & Domain Types
- `FormSubmissionResponse`: Authorized triage projection of stored metadata and payload.
- `FormSubmissionState`: Triage state enum (`New`, `Read`, `Handled`, `Spam`).
- `ListFormSubmissionsFilter`: Filter and pagination parameters for triage inbox queries.
- `SubmitFormResponse`: Intake response DTO (`id`, `accepted`).
- `UpdateFormSubmissionStateInput`: Triage state change input command.
- `FormSubmission`: Sea-ORM entity representing a stored form submission.

### GraphQL
- `FormsQuery`: GraphQL list query `formSubmissions(filter)`.
- `FormsMutation`: GraphQL mutations (`updateFormSubmissionState`).

## Minimum Contract Set

### Input DTOs/Commands
- `SubmitFormInput`: flat JSON map or urlencoded fields for public form submission.
- `ListFormSubmissionsFilter`: filter by `form_id`, `state` (`new`, `read`, `handled`, `spam`), page, per_page.
- `UpdateFormSubmissionStateInput`: target state. The operator is taken from
  authentication, not the command body.

### Domain Invariants
- Abuse controls: honeypot field `website` intercepts bots (stored as `spam`, responds identically to success).
- Per-identity rate limiting: `FORM_SUBMIT_RATE_LIMIT = 5` submissions per `FORM_SUBMIT_RATE_WINDOW_MINUTES = 10` minutes keyed by `(form_id, ip_hash)` in bound storage, returning `429`. The count and insert share one serialized write transaction.
- Payload bounds: maximum payload 16 KB, at most 50 fields, field names <= 64 bytes, field values <= 4096 bytes.
- IP hashing: client IP hashed with SHA-256 and salt `rustok-forms-ip-hash-v1:` for privacy.
- State transitions: `new -> read | handled | spam`, `read -> handled | spam`, `spam | handled -> read`. `handled` records `handled_at` and `handled_by`. The update requires the
  same tenant, submission ID and state that the service validated; a stale
  request cannot replace the winning operator's metadata.

### Events / Outbox Side Effects
- Intake writes the submission to owner storage. The historical `forms.submission.received` v1 wire contract remains in Events for previously accepted deliveries.
- One post-commit, best-effort transactional email call for a non-spam submission when both the host port and `FORMS_NOTIFY_TO` are present. The write key is derived from the stored submission ID and the deadline is three seconds. An unsuccessful attempt does not undo intake and is not retried here.

### Errors / Failure Codes
- `FORM_SUBMISSION_NOT_FOUND`: submission not found for tenant.
- `FORM_SUBMIT_PAYLOAD_INVALID`: field, payload or format validation failure.
- `FORM_SUBMIT_RATE_LIMITED`: intake rate limit exceeded (HTTP 429).
- `FORM_SUBMISSION_STATE_INVALID`: disallowed transition (HTTP 400) or
  concurrent state conflict (HTTP 409; reload before retrying).
- `FormsError::Database`: underlying database failure.
