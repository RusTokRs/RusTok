# Flex ports

`FlexAttachedSchemaReadPort` returns the ordered active field definitions for a
tenant and attached donor type. `FlexAttachedFieldPolicyReadPort` resolves the
classification and AI-export policy for a bounded set of donor field keys.
The policy result distinguishes explicitly configured policies from the
tenant-private default with export disabled.

`FlexVersionedAttachedSchemaReadPort` returns a complete, ordered snapshot with
a monotonic revision per tenant and donor. Revision zero is the initial state,
including when there are already definitions. An empty snapshot is valid. Every
copy of the same revision carries the same definitions in the same order.

The schema and policy read ports require a tenant and a deadline in `PortContext`. The embedded provider
reads registered stores in the application host. The standalone gRPC adapter
implements the versioned read for Product definitions over the same Flex source.
Enable `grpc-client` or `grpc-server` for the adapter. The server authorizes the
Product schema credential against a tenant allowlist and protects the RPC with
TLS or explicit loopback HTTP in local development. See the
[Flex service setup](../README.md#configured-versioned-schema-service).


The native historical donor storage contract
(`FlexAttachedValuesReadPort<C>` / `FlexAttachedValuesTransactionPort<T>`)
covers exact-locale and bounded batch reads, exact locale replacement, and
complete localized cleanup for User, Order and Topic. Scope envelopes bind tenant,
donor and exact identity/locale; consumers verify each proof before completing
the donor operation. The generic connection/transaction is the admitted
caller's snapshot, never opened or committed by the selected Flex provider.
The aggregate owner keeps schema, metadata and pure validation. No ORM, Core
runtime or gRPC transaction implementation is imported into this package.

The selected native **generic attached storage** contract
(`FlexGenericAttachedValuesTransactionPort<T>`) applies to the historical
`taxonomy.category` donor and explicitly registered generic native donors,
whose shared and exact-locale values both belong to Flex. It is separate from the historical donor metadata contract.
The caller obtains a scoped schema-generation fence before locking the
canonical Category owner, then verifies scoped update/read/clear evidence.
Semantic change controls the Taxonomy owner's revision. Hard deletion uses
a distinct operation that removes all capability rows and records the final
Translation tombstone when prior resource state exists; field clear retains
the donor and does not emit a hard-delete tombstone. Cleanup works regardless
of tenant Flex enablement and must fail closed if the selected participant or
installed storage is unavailable. All operations use the caller transaction.

`FlexGenericSchemaTransactionPort<T>` is the selected generic definition
authority for Accounting documents and Taxonomy categories. It provides a
portable active-definition snapshot or a scoped generation lease; the caller
verifies the scope and keeps the transaction open through the owner write.
The implementation uses the same bounded owner definition store and generation
barrier as definition mutations. The schema-only port does not own donor values.

New native donors contribute a FlexDonorRegistry descriptor in a selected
module hook. They cannot claim a different module's namespace or a historical
identity. The selected storage provider rejects unknown donor identities before
accessing storage. A FlexGenericDonorAdmissionPort<T> returns a scoped
transaction with the exact canonical authored locale and a neutral presentation
fallback, independent of publication policy; donor
operations additionally authorize the owner, verify the admission and storage
proofs, and keep schema/owner/cleanup work atomic. No ORM type is imported by
the port. This opt-in path is headless; standalone language context is a separate
cutover.
