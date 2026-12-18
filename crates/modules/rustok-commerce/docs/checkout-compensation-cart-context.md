# Checkout Cart compensation

Buyer-facing Cart reads and writes keep their normal guest-token guard. A
background worker or admin compensating a failed checkout does not have the
buyer token and must not request, persist, or bypass it through a buyer port.

In the embedded profile, Commerce finishes Payment, Order and Inventory
compensation through their owner contracts before settling Cart. Commerce's
journal checks the tenant, operation, compensating status, lease owner and lease
expiry and writes the terminal checkpoint in a transaction. Commerce passes the
Cart ID from that locked journal row, not an input Cart ID, to Cart's embedded
`settle_failed_checkout_in_tx` owner operation, using the same transaction.
The operation reads only Cart state and changes `checking_out` to `active`;
`active` is a no-op, an abandoned Cart conflicts, and a completed or unknown
state requires reconciliation. There is no Cart snapshot or token in the
settlement result.

The Cart status, terminal checkout journal and closed-admission outbox event
commit together. If Cart refuses or its write fails, all three roll back and
Commerce uses the existing retry/reconciliation policy. Already committed
Payment, Order and Inventory effects remain owned by their respective
idempotent contracts. A completed replay does not touch Cart. The boundary
keeps owner failures out of public and journal text.

This is an embedded, shared-transaction owner contract, not a distributed Cart
provider contract. It applies to single and swept admin compensation and staged
storefront recovery. No schema change or connector is required. Superseded
source-review evidence for the former snapshot/release adapters is historical;
the mounted compensation integration tests exercise the current contract.
