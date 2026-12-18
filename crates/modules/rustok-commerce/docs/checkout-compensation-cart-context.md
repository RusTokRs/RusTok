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

### Inventory reservation without a checkpoint

An executing worker can create or replay a journaled reservation only under its
current, unexpired checkout lease. Commerce locks the checkout operation while
it reads the Cart-owned line binding and commits the reservation identity. If
compensation closes execution first, a stale worker cannot add a reservation
after compensation has enumerated the checkout's holds. The lock is released
before calling Inventory; this does not revoke a request already sent.

A planned reservation carries the stable Inventory identity, but its status
does not prove that the Inventory transaction failed to commit. Compensation
asks the selected owner to release that exact identity on the expected variant.
Inventory validates this scope before any stock change; a match on a different
variant does not authorize release. A verified receipt
recovers the original location and records the release, including a replay
whose released quantity is zero. It never reserves again.

If the owner reports that this planned identity does not exist, the checkout
requires manual reconciliation and Cart remains locked. This observation does
not fence a reserve that may still commit. Provider timeouts and storage
failures retain the existing retry path. Automatic closure on absence requires
an Inventory-owned guarantee that the original identity is retired.

### PostgreSQL regression

The opt-in mounted HTTP test uses PostgreSQL with Cart, Payment, Order, and
Outbox migrations and fixture tables for the Commerce journals. It interrupts
compensation after the test Payment provider records cancellation, retries after
the lease expires, and forces a Cart write failure. The checkout remains
retryable with the guest Cart locked and no closed-admission event. The sweep
then releases Cart and publishes exactly one closed-admission event, without a
second Payment cancellation or weakening the buyer's guest-token requirement.
The PostgreSQL fixture races a stale planner against a separate transaction
that closes execution. Planning waits for that transaction, then refuses to
create an identity. Mounted compensation closes checkout and unlocks Cart
without leaving a new journal row behind.
The PostgreSQL fixture also reserves real stock on a physical Cart line through
the Inventory owner, before adoption by Order. Inventory releases the recorded
checkout reservation before the failed Cart settlement; the retry preserves
that committed release without touching an unrelated hold on the same SKU or
publishing a second Inventory change. When the journal points to a different
SKU, the owner does not release the original hold, and Cart stays locked for
reconciliation. The SQLite version keeps the digital-order
fixture; this test does not cover release of stock already adopted by Order.

```bash
RUSTOK_COMMERCE_TEST_POSTGRES_URL='<disposable PostgreSQL URL>' \
  cargo test --locked -p rustok-commerce --test fulfillment_read_port_failure_contract \
  postgres_mounted_checkout_compensation_rolls_back_and_retries_guest_cart_settlement -- --ignored
```
