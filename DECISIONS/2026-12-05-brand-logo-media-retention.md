# Durable Media retention for Brand logos

- Date: 2026-12-05
- Decision status: Proposed
- Implementation status: Not started
- Owners: rustok-brand and rustok-media maintainers
- Extends: [Product image Media reference retention](./2026-10-17-product-image-media-reference-retention.md), [Owner-local operations](./2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md)
- Supersedes: None
- Superseded by: None

## Context

Brand validates a new logo with the public Media descriptor before writing
`brands.logo_media_id`. Media can delete the asset after the read and before
or after the Brand commit. Storefront fallback to initials hides the broken
presentation but cannot repair the reference. The same issue affects embedded
and remote Media deployments.

## Decision

Use the existing Media reference hold capability, with a separate Brand-owned
UUID for each committed logo assignment. Acquire the exact durable hold before
a Brand transaction may publish the logo; release removed assignments only
after the Brand commit. Do not copy Product's release queue.

## Sources of truth and ownership

Brand owns the assignment and its opaque UUID. Media owns asset identity,
delivery, and holds. The hold is keyed by tenant, `owner_module = "brand"`,
assignment UUID, and Media asset UUID. Use typed Media ports only. The public
descriptor is still the storefront read and the admission check; the hold is
not a guarantee that delivery or public presentation is permanently available.
The host selects public image admission and hold read/write from the same
Media authority. The deployment must authorize Brand's exact owner namespace
for retain, confirmation, and release.

## Invariants

### Allowed states

- No logo and no live assignment; or one logo with its own matching Media hold.
- Several brands using one image, each with a separate hold.
- A conservative orphan hold pending reconciliation after a conflict, unknown
  Brand commit, or interrupted release.

### Forbidden states

- Reuse of an assignment UUID for a later assignment, even when changing
  `A → B → A`. Brand ID alone is not a suitable reference ID.
- Admission via an unpaired fallback to embedded Media when the selected
  Media authority is remote or unavailable.
- Release of a live or provisionally retained assignment based on a single
  orphan observation or an uncertain transaction result.

## Non-goals

Do not change banner semantics, uploads, public URL construction, Product
retention, or the admin command shape. No distributed transaction or cross-owner
foreign key is required.

## Data, transaction, and concurrency boundary

Normalize local input and verify the target first. Allocate the assignment
UUID server-side; never derive it from a client-controlled field. An admitted
retry that can resume the same write must reuse its prepared identity. After
public image validation, retain and confirm the exact current Media hold
before opening the Brand write transaction. A historical Media receipt alone
is not sufficient. In the Brand transaction, serialize assignment changes on
the brand row, revalidate the expected prior assignment and commit the new
assignment and any removal fact atomically. A losing writer never releases its
candidate during unwinding. Omission does not touch the assignment; explicit
clear and Brand deletion must not require synchronous Media availability.

## Context dimensions

Use the admitted tenant and actor and propagate the idempotency, trace and
deadline context through owner ports. A deferred trusted delivery gets its own
bounded attempt deadline and stable command identity. Locale and channel may
shape display but do not alter retention identity.

## Events and projections

When replacing, clearing or deleting a protected logo, Brand emits a typed
detachment fact for the old tenant, assignment and asset, through the
host-selected transactional Events writer. The Media release subscriber is the
named durable consumer; wire its acknowledgement and replay before enabling
the publisher. Media releases only the exact old hold; repeats are idempotent.
Acknowledge release only when the owner confirms the exact old hold is absent.
A valid stale detachment cannot address a new assignment of the same image.
No projection or index participates in deletion admission.

## Failure semantics

Missing or inconsistent Media authority fails new assignment admission closed.
A transport timeout or unknown commit outcome is not evidence that a hold can
be released. A release failure is retryable through managed delivery and cannot
turn an already committed Brand removal into a failed response. Operator scans
report missing, mismatched and orphan holds; only positive proof of committed
removal, or a separately authorized repair after writer quiescence, permits
orphan release.

## Migration and cutover

Add nullable Brand assignment IDs without changing shipped migration identities.
Pause old Brand writers and destructive Media operations, then provision existing
logos in bounded tenant pages. Backfill retains before compare-and-set on the
exact legacy Brand row; missing or inadmissible assets require explicit operator
resolution. Preserve uncleared rows for review. Resume Media deletion only once
legacy rows are accounted for, exact holds are confirmed, and every writer uses
the new command. Account for tenant purge and drain detachment deliveries before
rolling back the release consumer or switching Media authority.

## Alternatives considered

- A second public-image read before commit still races deletion.
- Retaining after commit admits an unprotected relation.
- Reusing a UUID across replacements makes delayed detachments unsafe.
- A local release queue duplicates the canonical durable delivery path.

## Verification

Exercise SQLite and PostgreSQL owner transitions plus native and remote Media:
active holds fence delete, sharing an asset isolates brands, delayed release
after `A → B → A` preserves the new hold, rollback and lost acknowledgements
never release a live hold, and a racing backfill cannot overwrite a replacement.
Verify both admin transports, cross-tenant refusal, lease/deadline handling,
tenant purge and drain under supported Events profiles.

## Consequences

The design prefers conservative storage retention to deleting a live logo.
Deployment requires a legacy backfill and a verified release subscription. Until
cutover, logo admission remains read-only and does not prevent Media deletion.
