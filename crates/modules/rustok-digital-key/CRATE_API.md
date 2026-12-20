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
| `POST /api/digital-keys/invoices/lookup` | Receipt's OAuth service app | `digital_keys:resolve` |
| `GET /api/digital-keys/invoices` | Direct user | `digital_keys:read` |
| `GET /api/digital-keys/invoices/{id}` | Direct user | `digital_keys:read` |
| `POST /api/digital-keys/invoices/{id}/approve` | Direct user | `digital_keys:execute` |
| `POST /api/digital-keys/invoices/{id}/reject` | Direct user | `digital_keys:execute` |
| `POST /api/digital-keys/invoices/{id}/disclose` | Direct user | `digital_keys:resolve` and `digital_key_secrets:read` |
| `POST /api/digital-keys/imports` | Direct user | `digital_keys:update` |
| `GET /api/digital-keys/imports/template/{format}` | Direct user | `digital_keys:update` |
| `GET /api/digital-keys/stock` | Direct user | `digital_keys:read` |
| `GET /api/digital-keys/workspace` | Direct user | `digital_keys:read` |
| `GET /api/digital-keys/units` | Direct user | `digital_keys:read` |
| `POST /api/digital-keys/units/{id}/reveal` | Direct user | `digital_keys:read` and `digital_key_secrets:read` |
| `POST /api/digital-keys/accounting/{operation}/{id}` | Direct operator | `digital_keys:execute` and `accounting:update` |
| `POST /api/digital-keys/availability` | Bound OAuth service app | `digital_keys:read` |
| `POST /api/digital-keys/pool-report` | Bound OAuth service app | `digital_keys:read` |
| `POST /api/digital-keys/invoices/{id}/delivery` | Receipt's OAuth service app | `digital_keys:resolve` |
| `POST /api/digital-keys/invoices/{id}/delivered` | Receipt's OAuth service app | `digital_keys:resolve` |

## Platform Capability Bindings

The host provides Auth, RBAC, tenant resolution and effective module
availability. The route requires an explicit Authorization header. OAuth
service requests require the matching scope and a configured binding. The
database stores ciphertext, key IDs and keyed fingerprints. Deployment-owned
`SecretRef` bindings resolve the AES-256-GCM and HMAC-SHA-256 keys.

The uncached workspace response contains only operator capabilities.
`can_receive`, `can_reveal` and `can_decide` check update, separate secret
read and execute grants independently. A bound Accounting provider and
effective tenant enablement are required for `can_post` and
`can_read_journal`. Posting also checks both posting permissions. Reading
the journal requires `accounting:read`. The journal, enabled Flex and both
definition list and entry read permissions gate `can_read_fields`.
`can_create_fields` additionally checks Accounting management and Flex
definition creation. `can_edit_fields` checks Accounting and Flex entry
updates. Hints expire with the current context. Each operation still enforces
its own permission and module policy.

## Domain Collaborations

The external app supplies invoice metadata. Digital Keys owns stock and
operational cost of issue. Magento sends the customer email. Digital Keys
passes its document ID and stock amounts to Accounting's
`AccountingDocumentPostingPort`. Distribution supplies the embedded provider
when both owners are selected. Digital Keys checks tenant enablement and both
posting permissions before calling it. The native Commerce cutover remains
tracked in the implementation plan.

## Minimum Contract Set

### Input DTOs/Commands

- Submit `invoice_id`, `invoice_number`, `order_id`, `store_id`, and `lines`.
  Each line has `line_id`, `pool`, and whole-unit `quantity`. An invoice can
  request up to 500 units. Intake returns `{"id":"<receipt UUID>"}`. Optional
  `paid_at` is the external payment-confirmation timestamp in UTC milliseconds.
  An identical receipt replay can fill a missing timestamp and preserves an
  existing timestamp.
- Import sends the exact file bytes with batch UUID, format, supplier or
  source document, destination location, pool, a three-letter uppercase
  currency code and decimal unit cost. Minor-unit precision follows the
  platform money contract, including its default for unlisted codes.
- Template download returns a CSV, XLSX or XML attachment with a sample
  key. Replace the sample before importing stock.
- List invoices with `offset`, optional exact `sales_channel`, and
  `pending_only=true` to queue unassigned, unrejected orders. Inspect a
  receipt UUID for line and batch
  allocations. Stock requires `pool`, accepts `offset` and an optional UTC
  millisecond interval `[from_ms, until_ms)`. Lists return up to 100 rows.
- List inventory units with optional exact `pool`, `batch_id` and
  `sales_channel` filters, and millisecond issue bounds
  `[issued_from_ms, issued_until_ms)`.
  The response contains up to 100 unit IDs and their acquisition and issue
  metadata. Pass `next_before_id` as `before_id` with the same filters for
  the next page. `unit_cost` is an exact decimal string in the row currency.
  `sale` is null until issue. Once issued, it contains the external `store_id`,
  `order_id` and the nullable `channel` recorded on invoice intake from
  the authorized store binding. Operator invoice views expose the same label
  as `sales_channel`. A row identifies the actor who received the batch and
  the actor who authorized allocation. The sale contains the payment timestamp,
  first connector retrieval, and handoff acknowledgement when recorded.
  `receipt_id` identifies the source document for an Accounting issue entry.
  `invoice_id` and `line_id` identify the original external invoice and its line.
  The list returns metadata and `can_reveal`, an operator capability hint.
- Stock disclosure takes one internal unit UUID and returns `{id, product_key}`
  after recording the direct operator, tenant, unit and time. It is read-only
  with respect to allocation and delivery.
- Approve atomically assigns keys. Reject terminates an unapproved request.
  Disclose returns only assigned keys and commits an audit row before response.
- Availability accepts `{}` to list all pools bound to the calling OAuth
  app, or a nonempty `pools` array to query a subset of that binding. It
  returns a map of pool names to current available quantities, including zero.
- The pool report accepts optional UTC millisecond bounds `from_ms` and
  `until_ms` for the half-open interval. It returns one row per authorized
  pool with `pool`, `received`, `sold`, `available` and nullable
  `updated_at_ms`. Receipts and current availability describe the pool.
  Sales count issues for the authenticated app and its bound store only.
  The latest activity in the interval considers receipts and those sales.
- Delivery fetch is limited to the submitting app's receipt. Magento calls
  `delivered` after mail handoff. Acknowledgement is idempotent and disables
  service disclosure for that receipt.
- Lookup accepts `{"invoice_id":"<external invoice ID>"}` and returns the
  existing receipt UUID and its `issued` flag for the calling tenant and app. It requires the
  receipt's store and pools to remain authorized. Digiseller uses it to
  replay delivery independently of changes to the current product pool.
- Accounting posting accepts `receive` with a batch UUID or `issue` with an
  approved invoice UUID. The owner checks the batch count or the allocation
  for each invoice line in the same query that reads the costs. Incomplete
  documents cannot post.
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
  stable tie-breaks. No key returns to stock after issue. A missing line,
  a short allocation or a mismatched pool blocks disclosure. Acknowledgement
  rechecks the authorized store and pools. Missing mandatory audit writes
  roll back the operation.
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

## Automatic stock posting

The native `digital_key.auto_post_stock` setting defaults to false. With
both modules installed, only newly committed stock movements made under
explicit opt-in can enqueue work. The queue contains the tenant, movement,
source UUID and authenticated human initiator, if any. It carries no keys,
buyer data or payment facts. The scheduled job rechecks module and settings
admission; disabling automation parks pending work and does not backfill old
stock when enabled again. An attempt already admitted to Accounting may
finish; disabling does not reverse a committed journal. An issue waits for enrolled receipt jobs for its
batches. Accounting's existing posting rules and document replay identity
remain authoritative for both manual and automatic processing.

`GET /api/digital-keys/accounting/{operation}/{id}` returns the tenant's
automatic job state, optional journal UUID and a stable reason, for
`receive` or `issue`. It requires an authenticated direct operator with
`digital_keys:read` and `accounting:read` while both modules are enabled.
A missing job is not found; querying never enqueues or replays work.

## Sale and refund evidence

`POST /api/digital-keys/invoices/{id}/financial-facts` records a source fact,
not an Accounting posting. It requires a bound service principal with the
`digital_keys:update` permission **and** OAuth scope. An existing bridge with
only fulfillment scopes cannot submit it. The receipt and line must belong to
that exact tenant, client and configured store. The existing paid timestamp is
a prerequisite for a capture, but it does not prove a financial amount.

Both kinds take `line_id`, `source_event`, `source_line`, `occurred_at`
(Unix milliseconds), `currency` and a positive integer `amount_minor`.
Preserve provider-issued, stable event and line references; do not use
customer metadata or generate replacement refs on retry. The bridge must send
the exact total for the referenced digital line, not a whole-order amount.

- `kind: "capture"` also takes the exact `quantity` of that paid invoice
  line. This version admits one capture per line; it does not infer a split
  across several payments or allocate charges for physical items.
- `kind: "refund"` takes the recorded `capture_id`, not a quantity. It must
  be on the same line and currency and cannot predate the capture. Concurrent
  refunds and confirmed chargebacks share the captured balance and cannot
  consume more than the capture in total.
- Repeating the same kind and source event/line pair for the same bridge
  returns the original UUID if the fact is unchanged. Changed evidence is a
  conflict, not an update. Refunds do not return issued keys to stock.

A direct operator with `digital_keys:read` and `accounting:read` can read
`GET /api/digital-keys/invoices/{id}/financial-facts` and
`GET /api/digital-keys/invoices/{id}/financial-facts/{fact_id}`. The list
accepts `before_id` and `limit` (default 50, maximum 100). Responses are
tenant-scoped and not cacheable. Source occurrence time and local receipt
time are distinct. A capture separately reports accepted refund principal
(`refunded_minor`) and chargeback principal (`charged_back_minor`); neither
is a mutable source amount.

This API does not independently query a payment provider. Only a trusted
adapter that has verified its source documents should receive the write scope.
Recording evidence does not enqueue a financial posting. Tax, discounts,
settlements and chargebacks need their own source evidence and acceptance.

### Explicit capture and refund posting

`POST /api/digital-keys/invoices/{id}/financial-facts/{fact_id}/post` takes
no posting parameters. A direct operator needs `digital_keys:execute` and
`accounting:update`, with both modules enabled and a selected Accounting
provider. The route reads the exact tenant, invoice and fact. It posts the
stored gross capture with the `digital_key_financial / capture` tenant rule.
A refund uses its own stored amount and currency, the original capture
fact, and the `digital_key_financial / linked_refund` tenant rule. Accounting
requires the original capture posting, preserves its journal link without
storno, and independently enforces the remaining amount. No stock, revenue,
tax or settlement rule is substituted. Accounting owns the journal time;
the occurrence timestamp stays on the source evidence.

The request returns the committed journal UUID. Accounting records the
financial fact UUID as the document ID. A retry returns the same journal UUID
and retains the first initiator. A missing rule returns 422; a missing or
reversed capture posting or an exhausted balance returns 409. No receipt,
source refund balance or stock movement is modified. This command does not
automate posting, initiate an external refund or add an external source.


### Confirmed settlement allocation

`POST /api/digital-keys/invoices/{id}/financial-facts/{capture_id}/settlement`
records one confirmed payout allocation for an existing capture. The trusted
bridge must have the `digital_keys:update` scope and permission and own the
invoice in its bound store. Supply the actual `payout_id` and `payout_line`
from the source, `settled_at` as UTC epoch milliseconds, a three-letter
`currency`, and integer minor units `gross_minor`, `provider_fee_minor`,
`marketplace_fee_minor` and `net_minor`. Zero fees must be supplied explicitly.
Gross must equal the captured amount in the same currency; both fees plus
net must equal gross. The settlement cannot precede the capture.

The capture admits one full allocation. An exact replay returns the same
record and `recorded_at`. An allocation cannot claim another capture with
the same tenant, bridge, payout and payout-line identity. Conflicting
evidence returns 409 and never replaces an accepted allocation. A payout
may cover multiple captures only through distinct source lines; an
unallocated payout total, split payouts, cross-currency conversions, netted
refunds and chargebacks are not admitted by this contract.

`GET` on the same path reads the reconciliation record for an operator with
`digital_keys:read` and `accounting:read`; it does not include unrelated
statement lines. Both responses are non-cacheable. Intake validates a
source-supplied allocation; it does not verify the provider independently,
start a payout, modify stock or call Accounting. Do not send estimated
amounts drawn from the order or payment total.

### Explicit settlement posting

`POST /api/digital-keys/invoices/{id}/financial-facts/{capture_id}/settlement/post`
takes no posting parameters. A direct operator needs `digital_keys:execute`
and `accounting:update`, with both modules enabled and a selected provider.
The command reads the stored payout allocation and passes its gross, net,
fees and currency to the [linked settlement port](../../rustok-accounting/CRATE_API.md#linked-financial-settlements).
The original capture must already be posted. The response is the committed
journal UUID; retry returns the same ID and retains the first operator.
A missing allocation returns 404, missing or incompatible rules return 422,
and an unposted or reversed capture returns 409. This is a journal command,
not a payout initiation or external statement import. The source date and
payout-line reference stay on the stored allocation.

### Confirmed chargeback evidence

`POST /api/digital-keys/invoices/{id}/financial-facts/{capture_id}/chargebacks`
records principal already debited by the payment provider for a single
digital line. The bridge needs the `digital_keys:update` scope and permission
and must own the invoice in its bound store. Supply the provider's stable
`dispute_id`, a stable precise `source_line`, `debited_at` as UTC Unix
milliseconds, the capture's `currency`, and the positive `principal_minor`
from the provider's confirmed debit. A debit cannot predate the capture.
Only one confirmed debit per dispute and capture is supported. A dispute
covering multiple captures needs a distinct source allocation for each one.

An identical source replay returns the same record; a changed amount or
source identity conflict returns 409. The evidence and the capture's debit
counter commit together. Refund and chargeback principal share the same
cap, so neither command can consume principal that the other has already
used. The endpoint does not admit opened disputes, recoveries, fee-only
adjustments or a guessed share of an order total.

A direct operator with `digital_keys:read` and `accounting:read` can read an
accepted record with
`GET /api/digital-keys/invoices/{id}/financial-facts/{capture_id}/chargebacks/{chargeback_id}`.
Both responses are non-cacheable. Recording evidence does not reverse
delivery, move stock, create a journal entry, or contact the payment provider.

### Explicit chargeback posting

`POST /api/digital-keys/invoices/{id}/financial-facts/{capture_id}/chargebacks/{chargeback_id}/post`
takes no posting parameters. A direct operator needs `digital_keys:execute`
and `accounting:update`, with both modules enabled and a selected provider.
It uses only the stored chargeback principal and currency via Accounting's
[linked chargeback contract](../../rustok-accounting/CRATE_API.md#linked-financial-chargebacks)
and the tenant's `digital_key_financial / linked_chargeback` rule. The
original capture must be posted already. A missing source returns 404;
a missing rule returns 422; an unposted or reversed capture or exceeded
principal returns 409. An exact replay returns the same committed journal
UUID and retains the first operator. No inventory or external dispute
action, automated posting, recovery or fee booking is performed.

### Confirmed chargeback recovery evidence

`POST /api/digital-keys/invoices/{id}/financial-facts/{capture_id}/chargebacks/{chargeback_id}/recoveries`
records principal already credited back by the provider for that exact
chargeback. The trusted bridge must own the invoice in the configured store
and have the `digital_keys:update` scope and permission. Supply the actual
credit's stable `source_event` and `source_line`, `credited_at` as UTC Unix
milliseconds, the original chargeback's `currency`, and positive integer
`principal_minor`. Winning the dispute without an actual credit is not
evidence. Credit time cannot precede the debit; fee credits are not included.

Partial credit records may share a chargeback. Together they cannot exceed
its original principal. The source credit and the limit update commit
together. An identical replay returns the original record; a reused source
with different evidence or a credit above the remaining principal returns
409. A direct operator with `digital_keys:read` and `accounting:read` can
read the record by appending `/{recovery_id}` to this path. Both responses
are non-cacheable. Intake does not reopen the capture's refund or chargeback
capacity, alter delivery, send money, or write a journal entry. The separate
Accounting recovery command is not yet available.
