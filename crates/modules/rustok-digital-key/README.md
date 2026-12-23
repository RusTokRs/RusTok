# Digital Keys

Digital Keys owns encrypted digital product stock in an optional embedded
RusToK module. Use it to receive supplier batches from CSV, Excel (.xlsx) or
XML, track stock by pool and location, and allocate keys to verified invoices
with an exact cost basis. Magento submits invoice metadata and receives an
opaque receipt. During delivery it fetches only keys assigned to its own
invoice and holds them in memory to send the buyer email.

The [inventory workspace](./docs/README.md#receiving-stock) lists keys by
pool or SKU and receives stock through manual entry and file import.
Open an invoice in the order grid to check the store, lines and quantities.
Operators with decision rights can approve or reject a pending request.
Its [Accounting section](./docs/README.md#accounting-workspace) opens posted
Digital Keys movements and edits their configurable document fields. Operators
can post stock receipts and issue costs through either admin client.
Both clients refresh the current tenant and operator permissions when the
window regains focus or the operator selects **Refresh**. Disabling Accounting
hides posting, the journal and its annotations. Disabling only Flex keeps
posting and the journal available. Neither action deletes saved documents.

- [Operator setup and API examples](./docs/README.md)
- [Backend contract](./CRATE_API.md)
- [Delivery and verification status](./docs/implementation-plan.md)
- [Custody decision](../../../DECISIONS/2026-12-09-digital-key-custody.md)

## Known limitations

Automatic stock posting defaults to off. A receipt in terminal conflict can
hold a dependent issue while the receipt lacks a journal ID. Verify the
[reconciliation path](docs/implementation-plan.md#installed-operator-scenario)
before enabling automation.

The workspace edits shared text, integer and yes/no fields and localized text.
Operators can post recorded captures and refunds through the
[financial facts API](./CRATE_API.md#explicit-capture-and-refund-posting).
The bridge can record a [confirmed payout allocation](./CRATE_API.md#confirmed-settlement-allocation)
against one capture; an operator can [post it to Accounting](./CRATE_API.md#explicit-settlement-posting).
The bridge also accepts [confirmed chargeback principal](./CRATE_API.md#confirmed-chargeback-evidence) against the shared refund limit.
Operators can [post the recorded chargeback](./CRATE_API.md#explicit-chargeback-posting) through the linked Accounting rule.
[Confirmed chargeback credits](./CRATE_API.md#confirmed-chargeback-recovery-evidence) can also be recorded without posting.
Live statement imports, financial posting UI, chargeback recovery posting, and native Commerce fulfilment remain
in the implementation plan.
