# Commerce GraphQL payment query owner-port and error safety

## Current direct selected public Payment projections (2026-12-27)

All seven Payment GraphQL queries use direct selected public Payment projections
from `rustok-payment-ports`; the old PaymentService facade, fake
PaymentError and task-local bridge are removed. Admin detail/list, Cart
reuse, latest Order collection and storefront Order refund list use
their respective owner port. The storefront refund list now uses the
dedicated Order-scoped refund reader rather than an administrative
projection. Only a typed detail NotFound yields null.

`CommercePaymentReadRuntime` carries the three portable runtimes;
the host's explicit optional selection overrides stale bare/aggregate
bindings. A missing detached capability refuses, never reconstructs
a local owner from DB. Actual authenticated actor and claims, channel,
locale and bounded deadline flow from the resolver context; native
factory composition belongs to the host or explicit fixtures.

The portable response proof validates tenant, collection or refund
resource identity, known lifecycle, nested collection/tenant bindings,
bounded unique page IDs, exact Cart/Order/customer filters and refund
scope. Refund pages explicitly include tenant and Order filter/identity
because the refund DTO does not contain an Order ID. Native owner and
transport consumers use the same proof; Cart reuse also verifies the
Commerce-admitted customer identity before exposing or adopting a
Payment collection.

The static GraphQL envelope preserves `PAYMENT_REQUEST_INVALID`,
`PAYMENT_RESOURCE_NOT_FOUND`, `PAYMENT_STATE_CONFLICT`,
`PAYMENT_TEMPORARILY_UNAVAILABLE`, `PAYMENT_RECONCILIATION_REQUIRED`
and `PAYMENT_CONFIGURATION_ERROR`. Retryability comes from the typed
PortError rather than guessing from its message. The mapper logs only
bounded identity/context shape, error kind and code length; raw owner
error/message and correlation values are not emitted. The broad Commerce topology P0 remains open
for Payment checkout execution/compensation, command runtime carriers,
provider SPI and journal/native reconciliation migration.

The locked offline read packet passed 609 distinct Rust cases; warmed Commerce/Admin SSR repeat passed 42 additional distinct admin cases (651 total, two ignored, zero failures). 106 source mutation regressions, the scoped architecture/transport checks and production marketplace-financial server compilation passed. See the [Commerce implementation plan](implementation-plan.md#selected-payment-read-runtime-and-projection-proof)
for scoped checks and outstanding deployment acceptance.

## Historical source status (prior diagnostic-only facade)

Status: `source_closed_unvalidated` (historical prior source evidence,
not a claim about today's verification).

The retained [source review](../contracts/evidence/graphql-query-payment-error-safety-source-review.json)
describes the earlier private facade and task-local read runtime.
Their original source-only assertions remain historical; this cut
deletes the facade and supersedes its embedded native fallback.
