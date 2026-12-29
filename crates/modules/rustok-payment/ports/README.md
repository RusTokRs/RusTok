# rustok-payment-ports

Native Commerce consumers can register Payment owner projections (admin, Order,
Cart), collection create/reuse/status, collection commands and refund commands
without importing the built-in Payment engine:

```rust,ignore
extensions
    .get_or_insert_with(rustok_payment_ports::PaymentCommerceBinding::default)
    .register_cart_read(payment_reader)
    .map_err(|error| rustok_core::Error::Validation(error.message))?;
```

Choose the corresponding `register_*` method for each scope. Duplicate
registration for a slot is a conflict; propagate it from the module hook.
Unregistered slots retain their existing composition. REST and GraphQL use
the selected port, and a failure never retries an effect against another owner.
The supplied adapter must preserve tenant/actor authorization, deadline, typed
errors and the same Payment authority, receipt, journal and reconciliation
semantics. A read binding is not permission to execute payment operations.

`PaymentAdminReadRuntime`, `PaymentOrderReadRuntime` and
`PaymentCartReadRuntime` carry only optional selected public trait objects.
An explicitly withdrawn slot overrides stale retained views and cannot
construct a native fallback. The host composes the actual native adapter,
while direct consumers carry the resolved actor, tenant, channel, locale
and deadline. The shared projection proof checks exact scope and nested
identities, known lifecycle and bounded unique pages. Refund pages attest
tenant and requested Order scope explicitly; refund rows themselves do
not contain Order identity. Both producer and consumer use these checks.


The three command carriers (`PaymentCollectionRuntime`,
`PaymentAdminCollectionCommandRuntime`, `PaymentAdminRefundCommandRuntime`)
use the same authoritative optional selection and typed unavailable result.
No detached consumer constructs a native Payment command adapter; explicit
fixture/host factories keep the provider journal, receipt and admission in
the owning module. Command responses must prove the requested tenant and
collection/refund identity; refund creation also binds the requested amount.

This publishes the Commerce owner ports. It does not replace the separate
processor/gateway SPI or Stripe deployment configuration, checkout execution
or compensation, or any existing local transaction.

The selected `CheckoutPaymentExecutionPort` and
`CheckoutPaymentCompensationPort` are independent owner capabilities. A host
may register them on `PaymentCommerceBinding` or publish optional selected
trait objects. Explicit absence never reconstructs local storage in a consumer.
Execution response proof binds the exact checkout identity and collection ID
before advancing a stage. Native provider journal/receipt and checkout
admission are still constructed by the owner in the serving host.

The selected reverse `CheckoutExecutionAdmissionPort` returns a record
attesting the tenant, checkout operation and positive generation. Missing
or foreign scope refuses extending claims; unwinding never reads admission.
The local `CheckoutPaymentAdmissionFencePort<T>` uses the checkout owner's
borrowed transaction to stamp the cart's claimable provider operations.
The consumer verifies the exact receipt before publishing its admission event.
No native database type is required by the portable package.

Commerce records the initial checkout collection ID only from the selected
`CheckoutPaymentExecutionPort::authorize_checkout_collection` response.
The public validator must prove exact tenant, operation, cart, order, customer,
currency, amount, plan hash and collection identity; the checkout journal
also verifies its durable snapshot-bound plan and requires an empty-cell CAS.
Generic checkpoints can only reassert the saved ID, not grant a first binding.

Marketplace financial consumers use the same selected `PaymentAdminReadPort`
for exact collection and refund projections. The owning host publishes an
optional selection for event, operator and worker paths, with explicit
withdrawal authoritative. `PaymentProviderEventSnapshot` and the processed
status vocabulary are portable normalized facts, not raw webhook payloads.
The normalized webhook result, callback context, typed apply error, observer
trait and selected observer carrier are also defined here. The same carrier
is shared by ingress and recovery; the callback runs after native domain
application but before the processed journal checkpoint. Exact provider,
delivery and replay identity are validated before dispatch. Observer failure
stops dispatch and leaves the event in the existing owner retry/recovery path.
Historical processed reversal recovery uses an independent optional
`PaymentProviderEventReadPort` registered through
`PaymentCommerceBinding::register_provider_event_read`. Point lookup requires
the trusted service context, exact tenant and event ID. The cross-tenant page
is a native worker-only capability restricted to signature-verified processed
refund/chargeback events; it is not a general journal query or remote tenant
endpoint. Both producer and consumer verify status, normalized identity,
bounded unique rows and strict `(processed_at, id)` progression. The host
owns the native journal factory; withdrawal is final. Live observers still
do not depend on processed-event history.
