# rustok-pricing-ports

The transport-neutral Pricing owner contracts. Depend on this package for
`PricingReadPort` (nine quote/projection/preview operations, including the bounded admin catalog list), `PricingWritePort`
(four price upsert/scope/discount/rule operations), their serializable DTOs and
the safe `map_pricing_port_error` presentation. The owner runtime re-exports
the same types for existing consumers; no parallel DTO or trait identity.
`PriceListOwnerPort` also publishes the existing create/update/delete identity
and localized-copy lifecycle with its canonical input and snapshot types. The
native owner retains its transaction and Translation journal; this is not a new
host-mounted CRUD API or a replay receipt.
Native implementation, money normalization, database/transaction participation,
and request admission/policy remain in the Pricing runtime. Reads carry the
original tenant, actor, locale, channel, correlation and a positive bounded
deadline (at most 30 seconds). Writes also require an idempotency key; its
presence is not a durable replay receipt. Missing price is an explicit
successful item, not an unavailable provider or mismatched SKU identity.

`StorefrontCardPriceReadPort` hydrates Products already selected by the catalog,
in request order, with an explicit optional price per Product. It does not
select, sort or page Products and cannot author prices.

The base package and optional gRPC-client feature do not depend on SeaORM,
SQLx, rustok-core, Product or Pricing owner runtime. Product identity/status
and projection subject types come from `rustok-product-ports`. The existing
storefront card-price gRPC transport remains the only Pricing transport
published here; the other contracts do not imply remote implementations,
durable command receipts, or cross-process transaction support.
