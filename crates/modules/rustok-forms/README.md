# rustok-forms

Form submission intake, abuse controls and lead triage for the RusTok content
surfaces. Pages built with the page builder point their form `actionUrl` at this
module. Forms stores submissions in its own database table and can send an
email notification after the submission is saved.

For the formal public contract and architectural boundaries, see [CRATE_API.md](CRATE_API.md).

The host binds [submission storage](../../libs/rustok-api/docs/README.md#bound-tables)
for each request. Forms receives the same service inputs on a single site
and on a shared deployment. REST routes, GraphQL fields and the existing
database layout remain unchanged.

## What it does

- **Intake** — `POST /api/forms/{form_id}/submit` (JSON, one flat object of
  scalar fields) and `POST /api/forms/{form_id}/submit/form` (HTML form
  encoding). Both answer `202 { "id", "accepted": true }`. The routes are
  declared as `SUBMIT_JSON_ROUTE`/`SUBMIT_URLENCODED_ROUTE`; the page-builder
  host mirrors the urlencoded one as its `forms`/`submit` provider endpoint
  template, and `scripts/verify/verify-fly-interaction-capabilities.mjs` fails
  when the two drift.
- **Abuse controls** — honeypot field `website` (any non-empty value is stored
  as `spam` and answers exactly like success), per-identity rate limit
  (`FORM_SUBMIT_RATE_LIMIT = 5` per `FORM_SUBMIT_RATE_WINDOW_MINUTES = 10`
  minutes, keyed by `(form_id, ip_hash) within the active project`, answer `429
  FORM_SUBMIT_RATE_LIMITED`) and payload bounds (`MAX_FORM_PAYLOAD_BYTES =
  16384`, `MAX_FORM_PAYLOAD_FIELDS = 50`, `MAX_FORM_FIELD_NAME_BYTES = 64`,
  `MAX_FORM_FIELD_VALUE_BYTES = 4096`).
- **Storage** — append-only `form_submissions` table (`m20261009_000003`):
  `id`, `tenant_id`, `form_id`, `locale`, `page_id?`, `payload` (JSONB),
  `state` (`new|read|handled|spam`, CHECK-constrained), `ip_hash` (SHA-256,
  salted with `rustok-forms-ip-hash-v1:`), `user_agent`, `created_at`,
  `handled_at?`, `handled_by?`. Indexes: `(tenant, form, created)`,
  `(tenant, state, created)`, `(tenant, form, ip_hash, created)`.
- **Email notification** — one best-effort call to the
  [public Email port](../rustok-email/ports/README.md) after a non-spam
  submission is committed. Requires a host-supplied `Arc<dyn EmailDeliveryPort>`
  and `FORMS_NOTIFY_TO`; setting a recipient alone does not install or enable
  SMTP. The template is selected by `FORMS_NOTIFY_TEMPLATE` (default
  `form_submission`). The platform supplies the storage binding. Forms supplies the submission ID,
  a three-second port deadline, and a stable write key. Forms does not retry.
- **Triage inbox** — admin routes and GraphQL for the module state machine:
  `new -> read|handled|spam`, `read -> handled|spam`, `spam|handled -> read`.
  `handled` records `handled_at`/`handled_by`. Permissions: `forms:read`,
  `forms:list` for listings, `forms:update`/`forms:manage` for triage.

## Endpoints

| Route | Auth | Purpose |
| --- | --- | --- |
| `POST /api/forms/{form_id}/submit` | public | JSON intake |
| `POST /api/forms/{form_id}/submit/form` | public | HTML form intake |
| `GET /api/admin/forms/submissions` | `forms:read` | list + filters (`form_id`, `state`, `page`, `per_page`) |
| `PATCH /api/admin/forms/submissions/{id}` | `forms:manage` | state transition |

GraphQL (tenant-scoped): `formSubmissions(filter)`, `updateFormSubmissionState(id, input)`.

## Configuration

| Variable | Meaning |
| --- | --- |
| `FORMS_NOTIFY_TO` | notification recipient; without this setting or a host-supplied port, inbox only |
| `FORMS_NOTIFY_TEMPLATE` | template id (default `form_submission`) |

## Native installation

The same composition selects the Forms runtime, Leptos inbox, and built-in Fly
intake. Email remains independent. Forms' schema package is in the installer
inventory even when Forms is not built; candidate removal does not delete
submissions or roll back the schema.

## Known Limitations

- Rate-limit identity comes from the host's trusted client IP, not from
  caller-supplied forwarding headers. Requests without a trusted identity
  share the `unknown` bucket.
- Optional email runs after the submission is saved. Send failures are logged,
  and the stored submission stays available in the inbox.
- `form_id` is an opaque slug taken from the author document; the module does
  not validate it against page documents and accepts any 1–64 character ascii
  slug, so typos in `actionUrl` create separate buckets instead of errors.
- The migration supports Postgres and SQLite; other backends are rejected
  explicitly.
