# Blog ports

Transport-independent contracts for consumers of the Blog owner. The host binds
the request identity before passing a `PortContext` to a provider.

## Public surface

- [`BlogPublishedPostReadPort`] resolves a published article by slug or historical
  route. [`published_post_read_scope`] validates the service claim, tenant,
  slug and bounded deadline. The owner enforces channel visibility and returns
  the publication timestamp and locale provenance. Consumers retain their
  request binding alongside the returned data.
- [`BlogEditorialDraftPort`] admits an editorial caller, prepares a new draft or
  reads an editable one, and saves its copy with a stable command UUID.

## Platform Capability Bindings

Both ports use the platform's `PortContext` and `PortError`. The host
authenticates the caller and limits grants to its current authority.

## Domain Collaborations

The embedded Blog owner implements the operations. Storefront consumers read
published articles; editorial consumers prepare and save unscheduled drafts.

## Minimum Contract Set

### Input DTOs/Commands

[`ReadBlogPublishedPost`] carries a slug and optional fallback locale.
[`SaveEditorialDraft`] carries the command identity, copy and optional
[`EditorialDraftRevision`] for an existing draft.

### Domain Invariants

Unauthorised, missing or expired service context fails admission. An admitted
read returns the same absence for an unknown, unpublished or channel-hidden
post. Draft saves recheck actor authority, editable state and revision. Supply
the command UUID as the context idempotency key.

### Events / Outbox Side Effects

Reads do not mutate posts. The Blog implementation owns draft writes, their
receipts and publication of the corresponding events.

### Errors / Failure Codes

The ports return typed `PortError` failures. A provider failure must reach the
consumer separately from an admitted lookup with no matching published post.
