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
normal projection checks. See [administrative commands](#shipping-option-administrative-commands) for writes.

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

## Shipping option administrative commands

A trusted native module can implement all four operations of
`ShippingOptionAdminCommandPort` without linking Commerce or the Fulfillment
engine. Register one writer for create, update, deactivate and reactivate:

```rust,ignore
extensions
    .get_or_insert_with(rustok_fulfillment_ports::ShippingOptionAdminCommandBinding::default)
    .register(shipping_option_writer)
    .map_err(|error| rustok_core::Error::Validation(error.message))?;
```

The host rejects duplicate registration through this hook and uses the
registered writer for both admin REST and GraphQL. With no registered writer,
the existing embedded path remains the default. Once selected, an error is
returned to the caller; it does not redirect a write to another owner.

Admin entry points derive a tenant-bound principal, attach the checked
`fulfillments:create` or `fulfillments:update` grant and pass the existing
deadline and idempotency key. REST still requires the caller's
`Idempotency-Key`; GraphQL retains its per-invocation key and does not promise
deduplication across client retries. Recognition of a key does not bypass
authorization. The result must belong to the tenant and the requested option,
and reflect the requested activation state when applicable.

A writer is an adapter to the same Fulfillment authority, not a second catalog
or receipt ledger. It must preserve input validation and translation revision
compare-and-set, atomic mutation/receipt/translation journal settlement,
payload and operation conflicts, and exact replay. Keep in-flight and replay
identities valid across deployment changes. Errors and unknown commit outcomes
must not be disguised as success or retried using another adapter. No remote
protocol, new ledger, or live provider switch is introduced here.
