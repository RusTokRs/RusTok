# rustok-fulfillment-ports

Fulfillment's shipping option read contracts. A module implements
`ShippingOptionReadPort` (storefront lists and individual projections) and,
when it provides administrative lists, `ShippingOptionAdminReadPort`.
Responses retain the existing Fulfillment wire shape.

The package has no database, carrier or migration implementation.
External providers can implement these traits without linking Fulfillment.
The server composition layer wraps selected readers in
`CommerceShippingOptionReadRuntime`; with no registered runtime binding, the
server selects the embedded implementation. Order/shipment lifecycle and write contracts are
not part of this extraction.

A separate Cargo workspace using these workspace crates by path must mirror
the root `fluent-bundle` and `fluent-syntax` patches while `rustok-api` uses the
vendored localization runtime. Cargo does not inherit patches from a path
dependency's workspace.
