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
