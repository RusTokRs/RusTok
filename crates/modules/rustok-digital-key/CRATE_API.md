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
| `POST /api/digital-keys/accounting/{operation}/{id}` | Direct operator | `digital_keys:execute` and `accounting:update` |
| `POST /api/digital-keys/availability` | Bound OAuth service app | `digital_keys:read` |
| `POST /api/digital-keys/invoices/{id}/delivery` | Receipt's OAuth service app | `digital_keys:resolve` |
| `POST /api/digital-keys/invoices/{id}/delivered` | Receipt's OAuth service app | `digital_keys:resolve` |

## Platform Capability Bindings

The host provides Auth, RBAC, tenant resolution and effective module
availability. The route requires an explicit Authorization header. OAuth
service requests require the matching scope and a configured binding. The
database stores ciphertext, key IDs and keyed fingerprints. Deployment-owned
`SecretRef` bindings resolve the AES-256-GCM and HMAC-SHA-256 keys.

## Domain Collaborations

The external app supplies invoice metadata. Digital Keys owns stock and
operational cost of issue. Magento sends the customer email. Configured
accounting rules post stock documents through the Accounting owner when both modules are enabled. The native Commerce cutover remains tracked
in the implementation plan.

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
- Availability accepts a JSON array under `pools` and returns a map of pool
  names to current available quantities, including zero.
- Delivery fetch is limited to the submitting app's receipt. Magento calls
  `delivered` after mail handoff. Acknowledgement is idempotent and disables
  service disclosure for that receipt.
- Accounting posting accepts `receive` with a batch UUID or `issue` with an
  approved invoice UUID. Values come from the owner stock and cost facts.
  The result contains the Accounting journal UUID. The same document and
  operation replay the same journal entry.

### Domain Invariants

- The batch UUID and its keyed content fingerprint identify an import replay.
  A duplicate unit in a different batch fails the entire import. Unit equality
  is exact and tenant-scoped, including across pools.
- The tenant, OAuth client ID and invoice ID identify one receipt. Replays
  must match the original normalized invoice and lines.
- Approval and rejection are mutually exclusive. Approval fills every line
  or rolls back. A trusted store can initiate approval in its delivery request.
  The owner consumes the oldest received batch first and uses
  stable tie-breaks. No key returns to stock after issue.
- Acquisition source, location, currency and cost remain attached to each
  assigned unit through its batch. Reports distinguish current available
  stock from issues during the selected period. All costs use integer minor units.
- Plaintext disclosure is audited and marked `Cache-Control: no-store`. Service access is scoped to the same receipt and ends at acknowledgement.

### Events / Outbox Side Effects

The embedded owner commits inventory and audit facts locally. Direct operator
posting uses a separate Accounting transaction and a stable operation ID.
Successful stock mutations are available for posting even when Accounting is
temporarily unavailable. The adapter sends cost totals and the source UUID.

### Errors / Failure Codes

`DIGITAL_KEYS_INVALID` for invalid input, `DIGITAL_KEYS_FORBIDDEN` for an
unauthorized principal or module, `DIGITAL_KEYS_NOT_FOUND` for an unknown
receipt, and `DIGITAL_KEYS_CONFLICT` for replay mismatches or conflicting
state. `DIGITAL_KEYS_PENDING` and `DIGITAL_KEYS_INSUFFICIENT_STOCK` indicate
operator-actionable states. `DIGITAL_KEYS_UNAVAILABLE` covers unavailable
storage, policy, or secret resolution. Public failures omit input values.
