# rustok-payment / CRATE_API

Native Commerce owner adapters register through [`rustok-payment-ports`](ports/README.md).
The defining package exposes the selected portable read and command carriers,
request/response DTOs and proof helpers. Native engine factories and
embedded persistence remain outside the contract crate.

### Marketplace Payment and normalized event read

Marketplace paid/reversal financial paths consume the existing selected
`PaymentAdminReadPort` with shared exact projection proof. The portable
`PaymentProviderEventSnapshot` contains only normalized event facts and
existing typed status vocabulary. The normalized webhook result,
callback context, apply error and observer carrier are defined in the
same ports package. Payment still owns native domain application and
journal storage; its observer is dispatched before the processed
checkpoint, not after it. The independent selected
`PaymentProviderEventReadPort` supplies exact tenant/event lookup and bounded
signature-verified processed reversal worker pages; shared proof rejects
foreign scope or non-increasing cursors. The native factory lives only in
Payment; Commerce's production graph uses ports only.

### Selected checkout admission and journal fence

- `CheckoutExecutionAdmissionPort`, `ProviderExecutionAdmission` and the scope-bound
  record are defined in `rustok-payment-ports`. The native Payment claim gate
  refuses absent, unverified or non-positive admission before extending a charge.
- `CheckoutPaymentAdmissionFencePort<T>` is a local borrowed-transaction
  participant. The host composes `in_process_checkout_payment_admission_fence_port`;
  the checkout writer verifies the receipt and commits the admission event only
  with the Payment generation stamp.

### Selected Commerce checkout capabilities

- `CheckoutPaymentExecutionPort` and `CheckoutPaymentCompensationPort` are defined in `rustok-payment-ports`.
- Both are independently selected by the host. The native factories preserve the provider journal and checkout admission; completed checkout recovery uses the same selected execution reader.
- Commerce first-binds a collection only from the selected authorization response at PaymentReady → PaymentAuthorized, using the portable response proof and its saved immutable plan. No native tenant-only collection existence lookup remains. Reassertion of an already bound collection uses its saved identity and CAS.

### Selected Commerce command capabilities

Commerce no longer contains a parallel Payment orchestration or provider
operation journal executor. The defining owner command capabilities below own
provider calls, receipt recovery and idempotency. Order cancellation adopts
the existing refund receipt through the selected refund command, using the
same creation key and provider-operation key.


- `PaymentCollectionRuntime`: create/reuse and status via `PaymentCollectionPort`.
- `PaymentAdminCollectionCommandRuntime`: authorize/capture/cancel via the owner command port.
- `PaymentAdminRefundCommandRuntime`: create/complete/cancel/retry via the owner refund command port.
- Each carrier exposes an optional selected trait object; explicit absence yields typed
  unavailability and cannot construct a native adapter.
- Host-only native factories are `in_process_payment_collection_port`,
  `in_process_payment_admin_collection_command_port` and
  `in_process_payment_admin_refund_command_port`. The collection command factory
  requires the checkout execution admission reader and selected provider registry.

## Public Modules
- `checkout_compensation`: Payment compensation ports and requests for checkout rollbacks.
- `checkout_execution`: Checkout payment execution port, admission checks, and request types.
- `dto`: Input and response transfer objects for payment collections, payments, and refunds.
- `entities`: SeaORM entity models for payment storage, collections, and provider events.
- `error`: Payment domain errors and result aliases.
- `migrations`: SeaORM migration definitions for payment schemas.
- `module`: Core `PaymentModule` definition and platform registration.
- `ports`: Payment collection ports, status requests, and snapshots.
- `providers`: Payment provider SPI registry, descriptors, capabilities, and manual provider.
- `services`: Domain services for payments, refunds, provider event journals, and admission.

## Platform Capability Bindings
- `PaymentModule` implements `rustok_core::module::RusToKModule` and `MigrationSource`.
- Declared as `ModuleKind::Optional`.
- Self-check returns `HealthStatus::Healthy`.
- Slug: `payment`.
- Permissions: `PAYMENTS_CREATE`, `PAYMENTS_READ`, `PAYMENTS_UPDATE`, `PAYMENTS_DELETE`, `PAYMENTS_LIST`, `PAYMENTS_MANAGE`.

## Domain Collaborations
- Default payment submodule of the ecommerce family.
- Owns payment collection and payment-attempt storage.
- Owns refund record storage and refund lifecycle state machines.
- Exposes `PaymentProviderRegistry` and `PaymentProvider` SPI for pluggable gateways.
- Provides `CheckoutPaymentExecutionPort` for checkout pipeline collection preparation, authorization, and capture.
- Persists payment and provider lifecycle changes in the Payment owner. Checkout publishes its own typed workflow events.
- Storefront Leptos package in `storefront/` (`rustok-payment-storefront`).

## Minimum Contract Set

### Input DTOs/Commands
- `CreatePaymentCollectionInput`: cart/order ID, currency, amount, payment method, metadata.
- `AuthorizePaymentInput`: collection ID, payment ID, amount, provider details.
- `CapturePaymentInput`: collection ID, payment ID, amount, provider transaction ID.
- `CancelPaymentInput`: collection ID, cancellation reason.
- `CreateRefundInput`: payment ID, amount, reason, metadata.
- `CompleteRefundInput`: refund ID, provider refund reference.
- `CancelRefundInput`: refund ID, cancellation reason.
- `PrepareCheckoutPaymentCollectionRequest`: checkout identity and metadata.
- `AuthorizeCheckoutPaymentCollectionRequest`: checkout identity, collection ID, provider details.
- `CaptureCheckoutPaymentCollectionRequest`: checkout identity, collection ID, metadata.

### Domain Invariants
- Denies float arithmetic (`clippy::float_arithmetic`) in favor of exact `Decimal` calculations.
- Strict collection state transitions: `Pending -> Authorized -> Captured` or `Cancelled`.
- Provider operation journals enforce tenant isolation and idempotency before external execution.
- Webhook delivery ID and replay/idempotency keys are strictly validated and tracked to prevent double-crediting.
- Amounts must be strictly positive; currencies must be 3-letter ISO codes.

### Events / Outbox Side Effects
- Payment and refund transitions are owner state. Publication of Payment lifecycle facts through Events is pending.

### Errors / Failure Codes
- `PaymentError::Validation`: input validation failures (negative amounts, invalid currency).
- `PaymentError::NotFound`: target collection, payment, or refund not found in tenant.
- `PaymentError::InvalidStatusTransition`: requested state transition not allowed.
- `PaymentError::Provider`: payment gateway execution error.
- `PaymentError::DuplicateOperation`: idempotent operation conflict detected.
- `PaymentError::Database`: underlying storage failures.
