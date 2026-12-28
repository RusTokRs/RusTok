# rustok-order / CRATE_API

Native Commerce owner adapters register through [`rustok-order-ports`](ports/README.md).
Public Order read, admin and post-order command types belong to the
defining portable package. `OrderAdminCommandRuntime` and
`OrderPostOrderCommandRuntime` carry an optional selected public trait
object; absence refuses commands and never constructs a native owner.
The host composes native adapter factories with its selected collaborators;
embedded persistence, receipts and transaction authority remain in Order.

## Public Modules
- `analytics`: Dashboard order statistics snapshot helpers.
- `checkout_order_recovery`: Recovery adapter for staged checkout order adoption.
- `checkout_owner_context`: In-process context ports for checkout order compensation and settlement.
- `dto`: Input and response transfer objects for order operations.
- `entities`: SeaORM entity models for order database storage.
- `error`: Order domain errors and result aliases.
- `migrations`: SeaORM migration definitions for order schemas.
- `module`: Core `OrderModule` definition and platform registration.
- `ports`: Order identity, completion, and status ports.
  `InProcessOrderStatusReader` is a tenant-scoped read-only projection of
  order ID, saved status, payment/shipping/delivery flags and total. It does
  not need the checkout authority, an event bus, or the full order response.
  `TenantOrderStatusReadPort` wraps that projection for trusted callers.
  Its authenticated actor and exact tenant are required, and the admitted
  ceiling and current persisted grants must each permit tenant-wide Order
  reads under the persisted role. Own-row access never qualifies. The
  operation does not accept a role inferred from request grants.
  The Order `server` profile explicitly enables `rustok-api/runtime` for
  `tenant_order_status_reader_from_host`; migration-only and transport-neutral
  ports do not select that host adapter.
- `services`: Order domain services and checkout identity recording.
- `status`: Typed order, change, and return status state machines.

## Platform Capability Bindings
- `OrderModule` implements `rustok_core::module::RusToKModule` and `MigrationSource`.
- Declared as `ModuleKind::Optional`.
- Self-check returns `HealthStatus::Healthy`.
- Slug: `order`.
- Permissions: `ORDERS_CREATE`, `ORDERS_READ`, `ORDERS_UPDATE`, `ORDERS_DELETE`, `ORDERS_LIST`, `ORDERS_MANAGE`.

## Domain Collaborations
- Default order submodule of the ecommerce family.
- Owns order write-side schema, persistence, and lifecycle transitions.
- Persists order snapshots and line items independently from catalog ownership.
- Persists item-level return lines in `order_return_items` with quantity and line-item validation.
- Persists typed adjustments (`order_adjustments`) as language-neutral promotion/discount snapshots.
- Exposes `CheckoutCompletionPort` and `CheckoutOrderIdentityPort` for durable transactional checkout completion.
- Exposes `CheckoutOrderLifecyclePort` and `CheckoutOrderLifecycleBinding` from ports for selected pending creation and separate confirmation with exact identity replay.
- Exposes `PaidOrderAdmissionReadPort`: bounded paid subset for selected recovery worker, owner-local exact lifecycle query.
- Exposes `CheckoutOrderProjectionReadPort` from the defining portable package for read-only, exact checkout operation/Cart/Order projections selected by the host.
- Publishes transactional order lifecycle domain events through the configured Events writer.
- Leptos admin package in `admin/` (`rustok-order-admin`).

## Minimum Contract Set

### Input DTOs/Commands
- `CreateOrderInput`: customer and currency context, line items, adjustments, tax lines, shipping total, metadata.
- `CreateOrderLineItemInput`: product/variant references, unit price, quantity, fulfillment requirement, metadata.
- `CreateOrderAdjustmentInput`: adjustment amount, source type, source ID, description, metadata.
- `CreateOrderTaxLineInput`: tax amount, rate, title, provider ID, metadata.
- `MarkPaidOrderInput`: order ID, payment transaction reference, payment method.
- `ShipOrderInput`: order ID, tracking number, carrier reference.
- `DeliverOrderInput`: order ID, delivery confirmation details.
- `CancelOrderInput`: order ID, cancellation reason code.
- `CreateOrderChangeInput`: order ID, change type, item diffs, adjustment diffs.
- `ApplyOrderChangeInput`: order change ID.
- `CancelOrderChangeInput`: order change ID, cancellation reason.
- `CreateOrderReturnInput`: order ID, return reason, item lines.
- `CompleteOrderReturnInput`: return ID, resolution type, refund/exchange references.
- `CancelOrderReturnInput`: return ID, cancellation reason.

### Domain Invariants
- Denies float arithmetic (`clippy::float_arithmetic`) in favor of exact `Decimal` calculations.
- Strict lifecycle state transitions: `Pending -> Confirmed -> Paid -> Shipped -> Delivered` (terminal), or `Cancelled` (terminal).
- In-process command receipts prevent duplicate replay and detect payload conflicts.
- Order lines maintain immutable catalog snapshots (`product_id`, `variant_id`, title, SKU, price) so catalog changes do not corrupt historic orders.
- Tenant isolation enforced across all database queries, migrations, and event payloads.

### Events / Outbox Side Effects
- Emits `OrderPlaced`, `OrderPaid`, `OrderShipped`, `OrderDelivered`, `OrderCancelled` domain events.
- Emits `OrderChangeCreated`, `OrderChangeApplied`, `OrderReturnCreated`, `OrderReturnCompleted` events.
- Order writes events on the same transaction as the owner mutation through
  `rustok_core::events::TransactionalEventBus`. The host supplies the transport.
- `load_order_stats_snapshot` reads owner order rows independently of event
  transport and retention. See the [dashboard statistics contract](docs/README.md).

### Errors / Failure Codes
- `OrderError::Validation`: input validation failures (negative quantities, invalid decimal amounts).
- `OrderError::NotFound`: target order, line item, change, or return record not found in tenant.
- `OrderError::InvalidStatusTransition`: attempted transition violates lifecycle state machine.
- `OrderError::DuplicateCommand`: duplicate command receipt with mismatched payload.
- `OrderError::Database`: underlying storage failures.

## Saved inventory bindings on OrderReadPort (2026-10-31; source continuation)

The root-exported `OrderReadPort::read_order_line_inventory_bindings` is mandatory, with no
default/fallback. `ReadOrderLineInventoryBindingsRequest` names one Order and 1..=1024
distinct non-nil Order-line IDs. `OrderLineInventoryBindingsSnapshot` returns tenant, Order
and exactly those `OrderLineInventoryBinding { order_line_item_id, variant_id, quantity }`
records, where Variant/quantity are immutable saved facts and explicit None is SKU-less.
The nullable Variant field must be present on decode; omission is an incomplete response.

Read-policy/positive-deadline admission and tenant parsing precede owner IO. The native
owner query joins the parent tenant and requested Order in the same bounded select; a
missing or foreign line refuses the whole batch. No private Order entity leaks to Commerce,
no complete priced Order is fetched, and no fresh Product/Pricing eligibility is used.
The existing shared bounded `OrderError` mapper remains canonical. The concrete consumer is
return-restock planning before resolution effects; original REST/GraphQL read operations,
UI wire DTOs and selected runtime composition remain unchanged.

These are source changes and unrun regression definitions, not compilation, SQL/mounted,
remote-provider, recovery or readiness certification. See the [read contract](docs/order-read-port.md#saved-binding-return-restock-continuation-2026-10-31).

### Embedded cancellation effects

The public `rustok-order-ports` defines `OrderCancellationTransactionPort<T>`,
`LocalOrderCancellationEffect<T>`, `LocalCheckoutOrderCompensationEffect<T>`
and the saved `OrderCancellationScope`. The native Order adapter is composed by
the host with `in_process_order_cancellation_transaction_port`; absence is
authoritative, not permission to construct a local service in Commerce.
Preflight and final cancellation use the same authority. The owner validates
the context and scope, admits the transition and runs the effect under the
same locked transaction as status and events. The native generic error
adapter and row decoding are private; callers only receive `PortError`.
The effect must not open another transaction, commit or perform remote I/O.
Ordinary no-effect cancellation retains its existing owner-native path.

For incomplete checkout, the host composes
`in_process_checkout_order_compensation_with_effect` using the selected
Commerce transaction participant. The regular compensation context and
durable Order-to-Cart binding must match before the effect can run. Order
admits only unpaid pending or confirmed Orders under its status lock;
already-cancelled replays never invoke the effect. The host fences any
trigger that would repeat the same stock disposition. Neither the scope
nor the participant trait imports a native database dependency in ports.
