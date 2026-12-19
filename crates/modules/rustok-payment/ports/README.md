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

This publishes the Commerce owner ports. It does not replace the separate
processor/gateway SPI or Stripe deployment configuration, checkout execution
or compensation, or any existing local transaction.
