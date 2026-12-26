# rustok-blog-ports

Published contracts for the [Blog owner](../README.md). Public article reads use
the canonical `PortContext`. A service supplies its admitted tenant, channel and
locale, the Blog public-read claim, and a bounded deadline.

`published_post_read_scope` returns a validated `StorageScope` and deadline.
The published article contains only article data. Consumers retain their
original binding when caching or forwarding the result.

`BlogPublishedPostReadPort` resolves an admitted published article by slug or
historical route. Hidden, unpublished and missing posts have the same absence
result. The projected article includes its publication timestamp and locale
provenance. The default package contains only these contracts.

See [CRATE_API.md](CRATE_API.md) for the contract and the
[Blog implementation plan](../docs/implementation-plan.md#first-standalone-blog-capability)
for the optional standalone profile.

## Editorial drafts

`BlogEditorialDraftPort` prepares draft creation or reads an editable draft and
saves a draft with a stable command ID. The authenticated caller sets the
tenant, user, current role, permission claims and deadline in `PortContext`.
Set the context idempotency key to the saved command UUID. The owner checks
the role and author scope, current draft state and revision. The operation
provides no scheduling or publication.
