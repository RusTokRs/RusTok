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
