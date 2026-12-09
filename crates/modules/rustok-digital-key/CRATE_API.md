# rustok-digital-key / CRATE_API

## Role

Embedded owner of encrypted product key units, acquisition batches, external
invoice intake, issue facts and disclosure audit. No independent executable.

## Public surface

- `DigitalKeyModule` declares lifecycle and typed permissions.
- `migrations::DigitalKeyMigrationSource` contributes the owner schema.
- `controllers::axum_router` provides the optional host HTTP route contribution
  with the `server` feature. The owner keeps service internals private.

## Primary entry points

All paths use the `/api/digital-keys` prefix and the resolved active tenant.

| Method and path | Principal | Permission |
| --- | --- | --- |
| `POST /api/digital-keys/invoices` | OAuth service app | `digital_keys:create` |
| `GET /api/digital-keys/invoices` | Direct user | `digital_keys:read` |
| `GET /api/digital-keys/invoices/{id}` | Direct user | `digital_keys:read` |
| `POST /api/digital-keys/invoices/{id}/approve` | Direct user | `digital_keys:execute` |
| `POST /api/digital-keys/invoices/{id}/reject` | Direct user | `digital_keys:execute` |
| `POST /api/digital-keys/invoices/{id}/disclose` | Direct user | `digital_keys:resolve` |
| `POST /api/digital-keys/imports` | Direct user | `digital_keys:update` |
| `GET /api/digital-keys/stock` | Direct user | `digital_keys:read` |

## Platform Capability Bindings

The host provides Auth, RBAC, tenant resolution and effective module
availability. The route requires an explicit Authorization header. OAuth
service intake additionally requires the `digital_keys:create` scope. The
database stores ciphertext, key IDs and keyed fingerprints. Deployment-owned
`SecretRef` bindings resolve the AES-256-GCM and HMAC-SHA-256 keys.

## Domain Collaborations

The external app supplies invoice metadata. Digital Keys owns stock and
operational cost of issue. Native RusToK payment and fulfilment, customer
delivery and general-ledger posting require separate owner collaboration.

## Minimum Contract Set

### Input DTOs/Commands

- Submit `invoice_id`, `invoice_number`, `order_id`, `store_id`, and `lines`.
  Each line has `line_id`, `pool`, and whole-unit `quantity`. An invoice can
  request up to 500 units. Intake returns `{"id":"<receipt UUID>"}`.
- Import sends the exact file bytes with batch UUID, format, supplier or
  source document, destination location, pool, ISO currency and decimal unit cost.
- List invoices with `offset` and inspect a receipt UUID for line and batch
  allocations. Stock requires `pool`, accepts `offset` and an optional UTC
  millisecond interval `[from_ms, until_ms)`. Lists return up to 100 rows.
- Approve atomically assigns keys. Reject terminates an unapproved request.
  Disclose returns only assigned keys and commits an audit row before response.

### Domain Invariants

- The batch UUID and its keyed content fingerprint identify an import replay.
  A duplicate unit in a different batch fails the entire import. Unit equality
  is exact and tenant-scoped, including across pools.
- The tenant, OAuth client ID and invoice ID identify one receipt. Replays
  must match the original normalized invoice and lines.
- Approval and rejection are mutually exclusive. Approval fills every line
  or rolls back. The owner consumes the oldest received batch first and uses
  stable tie-breaks. No key returns to stock after issue.
- Acquisition source, location, currency and cost remain attached to each
  assigned unit through its batch. Reports distinguish current available
  stock from issues during the selected period. All costs use integer minor units.
- Disclosure is restricted to direct operators and marked `Cache-Control: no-store`.

### Events / Outbox Side Effects

The embedded owner commits inventory and audit facts locally. There are no
outbox consumers for delivery in this profile.

### Errors / Failure Codes

`DIGITAL_KEYS_INVALID` for invalid input, `DIGITAL_KEYS_FORBIDDEN` for an
unauthorized principal or module, `DIGITAL_KEYS_NOT_FOUND` for an unknown
receipt, and `DIGITAL_KEYS_CONFLICT` for replay mismatches or conflicting
state. `DIGITAL_KEYS_PENDING` and `DIGITAL_KEYS_INSUFFICIENT_STOCK` indicate
operator-actionable states. `DIGITAL_KEYS_UNAVAILABLE` covers unavailable
storage, policy, or secret resolution. Public failures omit input values.
