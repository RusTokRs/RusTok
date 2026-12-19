# rustok-fulfillment-ports

Fulfillment's shipping option read contracts. `ShippingOptionReadPort` serves
storefront lists and individual projections; `ShippingOptionAdminReadPort`
serves administrative lists. Responses retain the existing wire shape.

Add one binding in the module's runtime registration hook:

```rust,ignore
extensions.insert(rustok_fulfillment_ports::ShippingOptionReadBinding {
    storefront: storefront_reader,
    admin: admin_reader,
});
```

The fields take `Arc<dyn ShippingOptionReadPort>` and
`Arc<dyn ShippingOptionAdminReadPort>`. One provider can implement both.
The host selects them as a pair; it does not fill in one reader from a
different provider. No Commerce or Fulfillment engine dependency is
needed in the provider for this registration. The server applies its
normal projection checks. Shipping-option writes are a separate contract.

A separate Cargo workspace using these workspace crates by path must mirror
the root `fluent-bundle` and `fluent-syntax` patches while `rustok-api` uses the
vendored localization runtime. Cargo does not inherit patches from a path
dependency's workspace.

## Shipment lifecycle reads

A trusted native module can supply shipment detail, filtered pages and
latest-by-order through `FulfillmentReadPort`, independently of the shipping
option catalog. Register one reader from the module registration hook:

```rust,ignore
extensions
    .get_or_insert_with(rustok_fulfillment_ports::FulfillmentLifecycleReadBinding::default)
    .register(shipment_reader)
    .map_err(|error| rustok_core::Error::Validation(error.message))?;
```

A second registration returns a conflict; propagate it from the registration
hook instead of choosing a reader by load order. The server prefers this binding over cached or built-in readers and shares the
selection across Commerce. It must represent the same Fulfillment authority as
the corresponding writers, not a second catalog of shipments. The adapter must honor the caller's tenant,
authority and deadline; failures are returned as typed errors, never retried
against embedded storage. A page includes the complete items for its
shipments and its total, but subsequent calls do not share a snapshot.
Administrative reconciliation requires `fulfillments:manage`; if unsupported,
the default method returns typed unavailability, not an empty queue.
The native reader remains the default when no binding is configured. This
does not introduce a remote transport or change shipment or shipping-option writes.
