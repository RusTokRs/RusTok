# rustok-order-ports

Native Commerce consumers can register Order projection reads, admin lifecycle
commands and post-order commands without importing the built-in Order engine:

```rust,ignore
extensions
    .get_or_insert_with(rustok_order_ports::OrderCommerceBinding::default)
    .register_read(order_reader)
    .map_err(|error| rustok_core::Error::Validation(error.message))?;
```

Use `register_admin_commands` or `register_post_order_commands` for existing
command scopes. A second registration for the same slot is a conflict; propagate
it from the module hook. `OrderAdminCommandRuntime` and
`OrderPostOrderCommandRuntime` carry only the selected portable command ports.
An explicit unavailable selection cannot reconstruct a native provider;
unregistered capabilities of an independent Order authority remain unavailable.
The host alone composes its native factories when it selects the embedded
owner.
Do not select adapters that disagree on the same Order authority. Keep tenant
and actor/grant checks, deadlines, exact typed errors and durable command replay.

Registration does not certify embedded provenance or authorize the host to
replace Order/Inventory transactional paths. Local checkout compensation, stock
effects and commits stay with their current owner and transaction. This is a
trusted native registration contract, not a new remote transport.

For AI enrichment, `TenantOrderStatusReadPort` exposes only the read-only status
projection. The owner requires a current tenant-wide Order read grant and an
authenticated user. Own-row grants never admit this port. The caller's
authenticated permission snapshot narrows, but never replaces, persisted
RBAC authority. Because this port does not transport authenticated original
role scope, the admitted permission ceiling must include an explicit Order
staff capability (such as `orders:manage`); a plain `orders:read` grant
cannot be widened by a subsequent promotion or by an AI agent role label.
The live RBAC scope is checked before and after the projection. This is
not a commit-time mutation fence or the checkout execution contract.

## Checkout owner contracts

`CheckoutOrderIdentityPort`, `CheckoutCompletionPort`,
`CheckoutOrderCompensationPort` and `CheckoutOrderPaymentSettlementPort`
are defined here with their existing typed requests and projections.
The Order engine implements these exact traits; it alone maps identity
rows into portable snapshots and retains the durable binding, transition
and settlement checks. No ORM, native transaction or provider journal
type is needed to consume these contracts. A port reference is not
admission to create an independent local writer; the selection of the
remaining native Order checkout factories is a separate integration cut.

The host may register `OrderCommerceBinding::register_checkout_payment_settlement`
to select the settlement writer. An explicit absent capability suppresses
native fallback; a completed checkout may still be read without that writer.
The consumer uses `validate_checkout_payment_settlement_response` to check
exact tenant, Order, paid lifecycle, and payment reference/method before
checkpointing.

`CheckoutOrderProjectionReadPort` supplies the full read-only Order projection
for an admitted checkout operation. Host selection uses
`OrderCommerceBinding::register_checkout_order_projection`; an explicit
absent binding refuses both fresh and completed checkout reads. Requests
carry the expected Cart and Order IDs with the durable operation ID.
Order verifies the stored identity without constructing or confirming
anything, then both owner and Commerce validate exact returned tenant,
Order and typed lifecycle. There is no separate recovery/adoption writer.

`CheckoutOrderLifecyclePort` exposes pending creation and confirmation as
separate commands. `CheckoutOrderLifecycleBinding` selects identity reads
and commands from one authority via `OrderCommerceBinding`. Native creation
observes the exact durable identity before effects and verifies the receipt
after the existing owner transaction; the canonical staged-order request
digest is defined here and excludes only its own derived metadata hash.
Consumer and owner validate returned identity, pending/confirmed lifecycle,
scope and frozen economics. Confirmation uses exact persisted
operation/Cart/Order identity, not free-form metadata. Commerce adopts
reserved Inventory before requesting confirmation. Missing writer binding
refuses fresh checkout but does not prevent a proved completed read.

`PaidOrderAdmissionReadPort` is a narrow recovery-service read: a bounded
distinct batch of at most 500 Order IDs, one tenant and the exact current
paid subset. It is selected via `OrderCommerceBinding::register_paid_order_admission`.
The native helper retains exact status `paid`, not shipped or delivered;
the public proof rejects foreign tenant, extra IDs and duplicates.
Commerce worker requires the selected Order admission and Fulfillment
recovery capability independently.

The checkout checkpoint first Order binding consumes the already selected
`CheckoutOrderIdentityPort`, verifies the exact persisted operation,
tenant, Cart, Order and snapshot before Inventory adoption and first
checkpoint, and thereafter reasserts an immutable Order ID with a CAS
predicate (no live owner existence lookup).


## Embedded cancellation participants

`OrderCancellationTransactionPort<T>` binds the admission read and final
ordinary cancellation to one selected native authority. Both calls use the
original cancellation context with write deadline and idempotency identity.
The consumer verifies exact tenant and Order before Fulfillment/Payment
effects, and exact cancelled state on final response. The local
`LocalOrderCancellationEffect<T>` and `LocalCheckoutOrderCompensationEffect<T>`
receive `OrderCancellationScope` from the owner under its status lock.
The portable package has no SeaORM dependency. Only the native owner
maps query rows to that scope. Both participants use the passed transaction,
never independently commit or repeat the Stock mutation through a trigger.
The compensation participant still has the distinct pending/confirmed
unpaid admission and durable checkout identity/attempt checks.
The host selects the transaction port explicitly (including an absent
capability); an arbitrary admin command provider cannot imply native
transaction provenance. No Commerce native Order factory is used in serving
HTTP/GraphQL or compensation. An explicit fixture may construct the native
owner adapter.


Marketplace paid-event recovery reuses `CheckoutOrderProjectionReadPort`
with the persisted checkout operation, Cart and Order IDs and frozen locale
context. The same selected authority is composed for checkout, domain events,
recovery and HTTP/GraphQL operator retry. Withheld authority refuses fresh
financial effects without reconstructing the native Order service.


Complete Order/return/change detail and pages use the shared
`validate_order_*_projection_response` / `validate_order_*_projection_page`
proofs for exact tenant/resource, saved nested scope, known lifecycle,
distinct bounded page identities and applied filters. The native owner and
GraphQL consumer use the same portable proof. `UnavailableOrderReadPort`
is an explicit selected-capability refusal, not an embedded fallback.
