# Digital Keys

Digital Keys owns encrypted digital product stock in an optional embedded
RusToK module. Use it to receive supplier batches from CSV, Excel (.xlsx) or
XML, track stock by pool and location, and allocate keys to verified invoices
with an exact cost basis. Magento submits invoice metadata and receives an
opaque receipt. During delivery it fetches only keys assigned to its own
invoice and holds them in memory to send the buyer email.

- [Operator setup and API examples](./docs/README.md)
- [Backend contract](./CRATE_API.md)
- [Delivery and verification status](./docs/implementation-plan.md)
- [Custody decision](../../../DECISIONS/2026-12-09-digital-key-custody.md)
