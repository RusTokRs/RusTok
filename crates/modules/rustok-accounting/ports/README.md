# Accounting owner ports

`AccountingDocumentPostingPort` applies the tenant's rule to an authorized
source document and returns the committed journal ID. See the owner contract
for tenant scope, deadlines, replay and initiator attribution. [Accounting API contract](../CRATE_API.md)

`post_linked_refund` applies a separate `linked_refund` rule against the
service's original posted capture. It preserves a journal link and enforces
the remaining captured amount. A provider implementing only `post_document`
returns `Unavailable` for linked refunds; callers must not fall back to an
unlinked posting.
