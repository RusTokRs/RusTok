# Accounting owner ports

`AccountingDocumentPostingPort` applies the tenant's rule to an authorized
source document and returns the committed journal ID. See the owner contract
for tenant scope, deadlines, replay and initiator attribution. [Accounting API contract](../CRATE_API.md)

`post_linked_refund` applies a separate `linked_refund` rule against the
service's original posted capture. It preserves a journal link and enforces
the remaining captured amount. A provider implementing only `post_document`
returns `Unavailable` for linked refunds; callers must not fall back to an
unlinked posting.

`post_linked_settlement` clears one posted capture using a single balanced
journal for net and fees. See [linked financial settlements](../CRATE_API.md#linked-financial-settlements)
for required tenant rules and replay behavior. Providers without this
capability return `Unavailable`; do not split the posting into generic calls.

`post_linked_chargeback` books confirmed principal against the posted capture
under a distinct rule. It shares the [capture limit](../CRATE_API.md#linked-financial-chargebacks)
with refunds; providers without this capability fail closed.


## Raw journal and storno

`AccountingJournalPort` publishes balanced raw line posting and full storno,
with `AccountingJournalReadPort` exposing the already-existing immutable
tenant-scoped journal read. `AccountingJournalRuntime` selects both together.
The storage-neutral DTOs, direction, validation errors and checked per-currency
arithmetic are shared with the native owner; its service re-exports legacy
symbols and maps validation failures into native errors.

Raw posting response verification checks exact line numbers, amounts,
directions and subconto dimensions. A storno is a full inverse of one original
journal and exposes `reverses_transaction_id`. Use the immutable original to
check scope and complete opposite postings before submitting a whole-journal
storno. Partial Marketplace corrections must not call full storno; a separate
explicit raw posting of the correction can represent its actual amount. The
latter does not establish an Accounting-linked document refund or automatically
reconcile the original. No dispatch, new persistence or generalized refund
routing is introduced by this publication.

## Document annotations

`AccountingDocumentAnnotationsPort<T>` is the selected native read/update/clear
and last-editor boundary for `accounting.document`. The caller admits the tenant,
Accounting and Flex and supplies the direct actor and existing transaction.
Accounting owns value storage and obtains the selected Flex schema within that
transaction. Verify the exact scope, locale and actor of the returned proof
before commit. Clear retains the journal and attribution even when definitions
are inactive. This contract does not import Flex or Accounting runtimes,
SeaORM or storage entities.
