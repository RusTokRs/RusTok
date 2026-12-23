# rustok-region-ports

Portable Region-owned read projections, tax-policy request/response models and read ports.
No owner runtime or storage dependencies. Embedded transaction admission remains a host
composition concern: a consumer requiring its existing write snapshot must select a
transaction-aware adapter instead of opening a separate owner read transaction.

`RegionCurrencyTransactionRead<T>` returns a tenant/Region-correlated currency
projection from a caller-borrowed native snapshot. The host chooses the transaction
handle type and owner adapter. No database driver or independent transaction is
part of the contract. This is not a remote cross-database snapshot protocol.
