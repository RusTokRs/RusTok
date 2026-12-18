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
normal projection checks. Shipment lifecycle and writes are separate contracts.

A separate Cargo workspace using these workspace crates by path must mirror
the root `fluent-bundle` and `fluent-syntax` patches while `rustok-api` uses the
vendored localization runtime. Cargo does not inherit patches from a path
dependency's workspace.
