# rustok-tax-ports

Portable Tax calculation request/response DTOs, the `TaxCalculationPort` and
shared request and result invariants. No owner runtime, database or provider implementation.
Hosts select a provider explicitly; consumers validate the request before invocation and its result before adopting
it and enforce the supplied deadline. Tax remains the owner of tax algorithms.
