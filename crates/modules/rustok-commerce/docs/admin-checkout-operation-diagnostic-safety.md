# Admin checkout operation diagnostic safety

Status: **source-ready / unvalidated**

## Scope

This slice hardens the shared `admin_checkout_operation_http_error` event used by:

- admin checkout-operation lookup;
- explicit checkout compensation;
- compensation sweep storage failures.

The mapper continues to receive the typed source error and the full internal context required for
policy selection and identity adoption. Only the diagnostic projection is changed.

## Bounded diagnostic projection

Immediately before the `tracing::error!` event, the internal context is converted to
`AdminCheckoutOperationDiagnosticContext`, which stores only `&'static str` shapes.

Required tenant and actor UUIDs are represented only as `nil` or `non_nil`. Optional checkout,
reservation, payment, refund, order, return, and change UUIDs are represented only as `absent`,
`present_nil`, or `present_non_nil`.

The typed error never reaches the event: the mapper consumes it to select a static policy tuple
`(status, code, message, error_kind)` before logging, so the event records the owner, source owner,
error kind, public code, HTTP status, boundary, and the static log message, and nothing derived from
caller identity or third-party error text. An earlier revision kept the error in scope behind a
`redacted` placeholder; the placeholder is gone because there is no error value at the log site.

Route entry lines follow the same rule: `log_admin_checkout_operation_route_entry` records
`tenant_id_non_nil`, `actor_id_non_nil`, the addressed operation's presence and non-nil shape, the
filter presence flags, and the typed reconciliation action label. The successful reconciliation line
records shape and the action/result labels only.

## Preserved behavior

This work does not change:

- permission checks or route inputs;
- operation, compensation, and sweep service calls;
- typed policy matching;
- source-owner routing;
- not-found identity adoption;
- public status, code, or message selection;
- the single `HttpError::new(status, code, message)` constructor;
- successful operation and sweep response bodies.

The broad source verifier now forbids the raw log lines this slice replaced instead of requiring
them: `scripts/verify/lib/bounded-diagnostics.mjs` defines the raw-directive rule set, and
`verify-commerce-admin-checkout-operation-error-context.mjs` applies it to this controller and to the
shared admin mappers.

## Remaining boundary

This slice does not close raw diagnostic payloads in other Commerce admin controllers, storefront
transports, owner adapters, or remaining non-`PortError` envelopes.
The broader ecommerce correlation-safe mapper task remains open.

## Later change: checkout reconciliation action surface

The deep e-commerce audit (`docs/audits/ecommerce-deep-review-2026-10-07.md`) added two handlers to
the same controller: `POST /admin/checkout-operations/{id}/actions` and
`GET /admin/checkout-operations/{id}/actions`. They report failures through the same
`admin_checkout_operation_http_error` event via `map_reconciliation_error`, so the bounded projection
and the single `HttpError::new(status, code, message)` constructor are reused unchanged. Their permission set is derived from the executed action
(`CheckoutReconciliationAction::required_permissions()`): `orders:manage` for the safe actions and
`orders:manage` + `payments:update` for `refund_full`, `refund_partial` and `void_authorization`. The
verifier expectation for the number of context-aware mapper callsites was updated from three to six
accordingly.

## Later change: bounded compensation retries and operational counters

The same change set bounds the compensation loop and makes parking observable.
`CheckoutOperationJournal::park_exhausted_compensation` moves an operation whose
`attempt_count` reached `MAX_CHECKOUT_COMPENSATION_ATTEMPTS` (8) from
`compensation_required`/`compensating` into `reconciliation_required` with the bounded code
`checkout.compensation_attempts_exhausted`; `POST /admin/checkout-operations/compensation-sweep`
reports those parks in the new `exhausted` field and reports a failed park with the bounded code
`checkout.compensation_exhaustion_park_failed` (logged with `error_kind`, never with raw error text).
An audited `retry_compensation` action grants one new claim after the automatic limit without
resetting the attempt counter. The claim consumes the authorization even if its worker later
stops; the next sweep parks an expired or failed over-limit claim unless an operator makes a
new decision. An identical request with the same key returns the recorded decision, even
when submitted concurrently. A different request with that key is rejected; neither
case grants another claim or publishes another event. An in-flight retry is
valid only for the parked attempt the service read; if checkout has run and
parked again before the write, make a new decision for the current state.
The same journal check applies when recording an external settlement.
Concurrent identical requests replay one decision without a second record
or event.

A write-off needs two authenticated administrators with `orders:manage`.
On the existing checkout actions endpoint, the approver submits `approve_write_off`
with `write_off_operator_id`, `reason` and optional `evidence_ref`. This appends an
approval but leaves checkout parked. The named operator submits `write_off`
with the returned decision ID as `write_off_approval_id` and the same reason
and evidence. Each action uses its own idempotency key. The approval is bound
to the tenant, checkout, parked attempt and both operators; it cannot authorize
a later park. An unverified approval returns `checkout_write_off_approval_required`.
Historical decisions are not approval receipts and no payment provider is called.

### Finding the right approval before closing checkout

In Next.js and Leptos, open **Commerce → Checkout reconciliation**. Select an
operation from the latest 50 awaiting reconciliation, or use its UUID directly
for older or already closed operations. The journal shows the latest 50
decisions and whether an approval is currently usable by you. The workspace
is read-only; use the operator API below to submit a decision.

1. List parked operations with `GET /admin/checkout-operations?status=reconciliation_required`.
2. The approver sends `POST /admin/checkout-operations/{id}/actions` with a new
   `Idempotency-Key` and a body such as
   `{"action":"approve_write_off","write_off_operator_id":"<executor UUID>","reason":"Reviewed case","evidence_ref":"ticket:42"}`.
3. The executor reads `GET /admin/checkout-operations/{id}/actions`. For approval rows,
   `write_off_actionable` is true only for the named executor with `orders:manage` and
   the same parked attempt. The action list also requires `orders:read`.
4. Send `{"action":"write_off","write_off_approval_id":"<decision UUID>","reason":"Reviewed case","evidence_ref":"ticket:42"}`
   with a separate idempotency key. Use the reason and evidence from the approval row.
   Refresh on 409; do not automatically retry under a new key.

The flag is a read-only UI hint. The command checks the approval again, so an already
rendered button cannot close a later attempt.

The admin GraphQL schema exposes the same read model for both admin clients.
The identifier is the checkout **operation** UUID, not the order or cart UUID.
Commerce must be enabled, and tenant scope comes from the authenticated request.
Unknown or foreign operation IDs return an empty history. The default limit is
50, bounded to 1–200.

```graphql
query CheckoutReconciliationActions($id: UUID!, $limit: Int) {
  adminCheckoutReconciliationActions(checkoutOperationId: $id, limit: $limit) {
    id
    action
    resultStatus
    operatorId
    approverId
    reason
    evidenceRef
    writeOffActionable
    createdAt
  }
}
```

The companion query `adminCheckoutReconciliationQueue(limit: Int)` requires the
same read permission and lists only `reconciliation_required` operations for the
current tenant. It returns the operation UUID, optional order UUID, and latest
update time. Refresh to remove closed operations or pick up newly parked ones.

`writeOffActionable` is null for non-approval rows. Approval and write-off
commands still use the existing REST endpoint.

## Later change: shared admin policies and the compensation variant gap

The payment, reserved-refund, order, and payment-orchestration HTTP policies moved to
`crates/modules/rustok-commerce/src/controllers/admin/mod.rs` — `payment_error_policy`,
`reserved_refund_error_policy`, `order_error_policy`, and `payment_orchestration_error_policy` — and
this controller reuses them through `type AdminCheckoutOperationHttpPolicy = AdminErrorPolicy`. Every
admin surface therefore makes the same envelope decision for the same owner failure, and only the
diagnostic line stays surface-specific.

Moving the policies left `map_compensation_error` without the `Payment`, `PaymentOrchestration`, and
`Order` arms of `CheckoutCompensationError`. The match was non-exhaustive, and a compensation failure
raised in the payment or order owner had no envelope at all. The arms are restored through the shared
policies, and both owner identity adopters (`adopt_payment_error_identity`,
`adopt_order_error_identity`) fill the diagnostic shapes before the line is emitted.
`verify-commerce-admin-checkout-operation-error-context.mjs` now derives the required arms from the
owner enums, so a variant added later fails the verifier instead of the build.

The historical native identity adopters and their domain-specific error arms
were subsequently retired when compensation became a selected public-port
workflow. Current diagnostics carry the established checkout/request identity
and bounded owner errors; the controller imports neither native Payment nor
native Order. The current guard prohibits reconstructing those error mappers.

## Evidence

- `crates/modules/rustok-commerce/contracts/evidence/admin-checkout-operation-diagnostic-safety-source-review.json`
- `scripts/verify/verify-commerce-admin-checkout-operation-diagnostic-safety.mjs`
- `scripts/verify/verify-commerce-admin-checkout-operation-error-context.mjs`

## Validation disclosure

No tests, Node verifiers, formatting, Cargo commands, workflows, or CI were run. No compile or runtime
status is promoted.
