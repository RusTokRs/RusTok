# rustok-region-ports

Portable Region-owned read projections, tax-policy request/response models and read ports.
No owner runtime or storage dependencies. Embedded transaction admission remains a host
composition concern: a consumer requiring its existing write snapshot must select a
transaction-aware adapter instead of opening a separate owner read transaction.
