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

A planned reservation does not prove whether an Inventory request committed.
Commerce calls `retire_unallocated_inventory_by_identity` on the selected owner.
If the owner certifies that the identity is retired, Commerce checkpoints
`retired_unallocated_at` on that same intent. The physical allocation status
remains `planned`; there is no location, Order line, or stock-release receipt.
The checkpoint is terminal and prevents a later allocation checkpoint. If the
owner says allocation already occurred, Commerce instead releases that exact
identity at its original location. Inventory checks the journal's expected
quantity, any previously recorded location, and the original Cart line before
changing stock. Once attached to an Order line, the reservation requires the
Order cancellation disposition; a cancelled Order response alone does not
authorize a Cart-side release. This also protects an adoption that Inventory
committed before Commerce saved the Order-line checkpoint. Only a
matching durable release receipt can replay with zero newly released units.
An older terminal row without this proof stays locked for manual reconciliation;
the original quantity must not be inferred from a zero balance. No compensation
path reserves or relocates stock.

Cart is settled only after the Commerce checkpoint succeeds. If writing it
fails after Inventory commits, the next attempt replays retirement or release
under the original identity. A scope mismatch or inconsistent ledger stays
blocked for manual reconciliation. Timeouts and storage failures preserve the
existing retry policy. A bare NotFound response never proves retirement.

Run the Inventory and Commerce migrations and upgrade every selected Inventory
writer before allowing checkout compensation workers to use this path. Older
writers that do not honor the Inventory retirement receipt may not run alongside
the automated settlement path.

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
reconciliation. If Inventory retires an allocation-free intent but the Commerce write fails,
checkout stays locked and the old reserve is refused. Retrying writes the terminal
checkpoint and unlocks Cart, with no inventory event or fake location.
For a recorded adoption, the PostgreSQL fixture installs the actual Order
lifecycle migrations. It proves the stock release and Commerce reservation
disposition roll back together with Order cancellation, then verifies that retry
settles the guest Cart once and leaves another hold on the same SKU untouched.
The default embedded Commerce provider on PostgreSQL and SQLite uses Order's
local cancellation contract for exact recorded allocations. Inventory checks the
same reservation, quantity, location and Cart/Order line provenance under its
item locks. A positively verified missing adoption checkpoint is repaired
before release. An exact hold still on its original Cart line is released in the
same Order transaction without inventing an Order-line checkpoint. That closes
the gap in which a delayed adoption could attach the hold to an already cancelled
Order, even if reopening Cart fails and must be retried. Contradictory evidence
requires manual reconciliation without reopening Cart. Checkouts without an
Order keep the separate Cart-bound settlement path.

Apply `m20261218_000003_fence_compensating_inventory_cancellation` before running
the updated provider. The Order transaction rechecks the live attempt under
the checkout lock after Inventory validation, even without a stock release.
A superseded attempt cannot change Order, the journal or the outbox. Each
sweep claim uses a fresh lease identity even if the same administrator or
worker reclaims the checkout. A delayed outcome cannot park the newer claim. The
`inventory_cancelled_at` receipt is written only when stock was released, and
makes the old Order trigger skip the already-handled cancellation. Completed
checkout and legacy paths retain their existing admission and fence rules.
A backend without the embedded release capability or an explicitly selected
alternative Order provider is not replaced by the Commerce default.

```bash
RUSTOK_COMMERCE_TEST_POSTGRES_URL='<disposable PostgreSQL URL>' \
  cargo test --locked -p rustok-commerce --test fulfillment_read_port_failure_contract \
  postgres_mounted_checkout_compensation_rolls_back_and_retries_guest_cart_settlement -- --ignored
```
