# Digital key custody and external invoice intake

- Date: 2026-12-09
- Decision status: Accepted
- Implementation status: In progress
- Owners: Digital Keys and Commerce
- Extends: [Owner-Local Operations](./2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md)
- Supersedes: None
- Superseded by: None

## Context

Magento duplicated digital product keys in an inventory table and order items.
An incident makes Magento unsuitable for holding plaintext or for independently
proving that a sale was paid or that a delivery address belongs to the buyer.

## Decision

Digital Keys is an opt-in embedded native module. It owns encrypted keys,
acquisition batches, receipt and issue facts, and stock and cost reports.
A batch identifies the source, stock location, pool and cost per key. A key
can be assigned once. Assignment fixes the issue timestamp, invoice line and
cost basis. Use FIFO within each pool and never combine currencies in a total.
Accounting retains ownership of the general ledger. A future native Commerce
integration must bind verified payment and buyer identity through their owners.

Magento sends committed paid-invoice facts under a tenant OAuth Service app
with intake-only authority. The app ID and invoice ID identify a request.
The normalized payload must match on replay. The response carries only an
opaque receipt. An independently authorized RusToK operator confirms payment
and approves atomic issuance. Only a separate audited operator operation can
read assigned keys for delivery over a trusted channel. Neither the OAuth app
nor any Magento callback can retrieve keys or customer claim credentials.

## Persistence and cutover

Stock acquisition, key assignment and receipts commit in owner transactions.
An insufficient pool fails the whole invoice. Use tenant-bound keyed fingerprints
for deduplication and authenticated encryption with row identity as associated
data. Deployment resolves key material outside the database. Reports select
metadata, with no plaintext in errors, logs, events, or audit rows.

Disable both old Magento modules at cutover. Reconcile available stock, old
order-item copies and public-media imports separately. Already issued keys must
never enter available stock. Historical cost and provenance require independent
source records. The cutover does not perform deletion or reuse incident stock.

## Verification

Exercise imports with leading zeroes, duplicate and invalid inputs, competing
issue commands, insufficient inventory rollback, replay, tenant scope and the
split between OAuth intake and operator access. Verify Magento on a staging
shop before switching invoice intake.
