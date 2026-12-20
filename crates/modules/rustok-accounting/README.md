# rustok-accounting

Accounting owns the tenant chart of accounts, posting rules, immutable
double-entry journal and trial balance. A posting rule maps a document type
and operation to debit and credit accounts. Any owner can supply a typed
source-document reference and exact amounts in currency minor units.

The embedded journal persists each entry, its lines and its replay receipt
atomically. Storno posts one inverse entry and retains the original journal.
[Linked financial refunds](./CRATE_API.md#linked-financial-refunds) use a
separate rule and reduce the remaining captured amount without reversing the
original entry.
Trial-balance totals are scoped to a currency, with opening and closing
balances and turnover for the requested period.

- [Operator setup](./docs/README.md)
- [Backend and HTTP contract](./CRATE_API.md)
- [Delivery and verification status](./docs/implementation-plan.md)

Flex adds configurable fields to journal documents when selected. The field
values are Accounting-owned annotations. The document source, monetary
dimensions and posted lines retain their ledger invariants. See
[Document custom fields](./CRATE_API.md#document-custom-fields).

## Known limitations

Operators use the embedded HTTP API and the Flex GraphQL operations.
An Accounting workspace for the admin clients and a durable Accounting
event publisher are pending.
