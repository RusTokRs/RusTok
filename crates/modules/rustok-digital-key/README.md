# Digital Keys

Digital Keys owns encrypted digital product stock in an optional embedded
RusToK module. Use it to receive supplier batches from CSV, Excel (.xlsx) or
XML, track stock by pool and location, and allocate keys to verified invoices
with an exact cost basis. Magento submits invoice metadata and receives an
opaque receipt. During delivery it fetches only keys assigned to its own
invoice and holds them in memory to send the buyer email.

The [inventory workspace](./docs/README.md#receiving-stock) lists keys by
pool or SKU and receives stock through manual entry and file import.
Its [Accounting section](./docs/README.md#accounting-workspace) opens posted
Digital Keys movements and edits their configurable document fields. Operators
can post stock receipts and issue costs through either admin client.

- [Operator setup and API examples](./docs/README.md)
- [Backend contract](./CRATE_API.md)
- [Delivery and verification status](./docs/implementation-plan.md)
- [Custody decision](../../../DECISIONS/2026-12-09-digital-key-custody.md)

## Known limitations

The workspace edits shared text, integer and yes/no fields. Stock postings
are initiated by an operator. The embedded native
Commerce fulfilment flow remains in the implementation plan.
