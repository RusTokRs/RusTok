# Forum quote references pin immutable localized content snapshots with publication proof

- Date: 2026-12-08
- Decision status: Accepted
- Implementation status: In progress
- Owners: rustok-forum
- Extends: [Forum first-publication event lifecycle](./2026-10-28-forum-first-publication-event-lifecycle.md)
- Supersedes: None
- Superseded by: None

## Context

Forum quote references currently pin `forum_relation_revisions.revision_id`. That
row identifies a localized mention/quote projection revision, not a content-history
revision. It stores a projection fingerprint but not the canonical localized body.
The separate topic/reply content-history tables have no durable mapping to a relation
revision. Some writers, notably exact UGC translation application, can update a
localized body without advancing the relation revision stream.

Consequently, a resolver cannot safely reconstruct the body named by a quote
reference. The current body may be newer, a content revision may be ambiguous, and
the fingerprint is one-way. A currently public status is not proof that a particular
historical body was ever admitted for publication.

The accepted first-publication lifecycle decision establishes the Forum-owned,
append-only `forum_domain_events` journal as the historical publication authority.
The host `sys_events` outbox is not a historical source of truth.

## Decision

**Accepted architecture:**

1. Keep `forum_relation_revisions.revision_id` as the stable quote-reference
   identity. Do not reinterpret it as a content revision ID.
2. Add immutable, tenant-scoped `forum_quote_content_snapshots`. Each row stores
   the exact target kind/ID, locale, topic title when applicable, canonical
   serialized discussion body, and the sequence number of the domain event emitted
   for that exact content capture.
3. Add immutable `forum_quote_revision_content` mappings. Every new relation
   revision maps to the exact content snapshot for its target and locale. Relation-
   only revisions may reuse the latest unchanged body snapshot.
4. Add immutable `forum_quote_content_publications` admission records. A snapshot
   is admitted only when it is captured while its topic is `open` or its reply is
   `approved`, or when it was captured while non-public and the target later
   transitions to those states. The admission row records the exact
   `forum_domain_events.sequence_no`, evidence kind and public status. It never
   infers publication from current status during a read.
5. Database triggers capture every topic translation and reply-body insert/update,
   append the exact locale-scoped content event, create the immutable snapshot, and
   append a relation revision when a body writer bypasses relation materialization.
   A relation-revision insert trigger maps the revision to the latest snapshot for
   that exact tenant/target/locale. The canonical relation service's later
   fingerprinted revision maps to the same snapshot.
6. Status-transition triggers append publication admission for the latest snapshot
   of every locale when a topic becomes `open` or a reply becomes `approved`.
   A body snapshot captured while already public is admitted against its own
   content event. Already admitted snapshots are not re-admitted.
7. At migration cutover, capture one new current-content snapshot for every
   existing localized topic/reply body, append a new relation revision for each,
   and admit only bodies whose current lifecycle status is public. This is a
   current-state cutover, not a historical backfill: pre-cutover relation revision
   IDs remain unmapped and unavailable.
8. New quote references require a matching snapshot mapping, publication admission,
   target Read authority, and current parent-topic Read/audience admission for
   reply targets.
9. The shared historical quote resolver returns only the exact mapped locale/body,
   verifies publication admission, then rechecks current target and parent access.
   It never falls back to the current body or another locale.
10. GraphQL, REST and Native APIs are adapters over the same Forum quote-read owner.
    No transport may resolve historical quote bodies independently.

## Sources of truth and ownership

- `rustok-forum` owns relation revisions, localized content snapshots, their
  mapping, publication-admission records and the public quote resolver.
- `forum_domain_events` is the canonical immutable lifecycle/content event journal.
  Content-capture events identify the exact snapshot; status-transition events
  establish later publication admission.
- Topic/reply current rows and audience policies remain the current-visibility
  authority; publication history does not grant current access.
- GraphQL, REST and Native APIs are adapters over the same Forum quote-read owner.
  No transport may resolve quote bodies independently or apply locale fallback.

## Invariants

### Allowed states

- A relation revision with an exact snapshot mapping and publication admission can
  be resolved only while current target access also succeeds.
- A relation-only revision may map to an existing exact body snapshot.
- A snapshot captured while pending receives no admission until a status-transition
  event makes its target public.
- A historical quote remains pinned to its original target, relation revision,
  localized body and locale.

### Forbidden states

- Returning current text for an older pinned revision.
- Resolving an unmapped legacy relation revision.
- Resolving a snapshot without publication proof.
- Inferring publication from the target's current status.
- Falling back to a different locale.
- Returning historical text after current target or parent access is revoked.
- Letting a transport bypass the canonical resolver or audience owner.

## Non-goals

- Replacing the existing topic/reply content-history model.
- Granting access to historical content solely because it was once published.
- Rewriting or fabricating legacy quote history.
- Changing the Forum first-publication event lifecycle or using host outbox events
  as durable history.
- Exposing the administrative revision-list API to ordinary readers.

## Data, transaction, and concurrency boundary

- Content event, content snapshot, relation revision and mapping are captured in
  the same database transaction as the body insert/update.
- Status event and publication admission commit atomically with the status
  transition.
- Database constraints bind tenant, target kind, target ID and locale to both the
  relation revision and content snapshot.
- Snapshot, mapping and publication rows are append-only and deletion-restricted.
- Quote resolution is a read operation; it does not repair or mutate history.
- Current access is re-evaluated for every resolution. A publication record is not
  an authorization grant.
- Duplicate admission for one immutable snapshot is idempotent. Conflicting
  target/locale mappings are rejected.

## Context dimensions

- Tenant: mandatory on snapshots, mappings, publication evidence and reads.
- Target: exact topic/reply kind and UUID.
- Locale: captured from the pinned revision; no caller-selected fallback.
- Principal: current authenticated/public reader context is checked on every read.
- Audience: current category/topic policy and host facts are evaluated through the
  canonical owner context.
- Lifecycle: topic `open` and reply `approved` are the publication states.
- Event sequence: exact immutable Forum journal rows are referenced; timestamps
  are not used to infer publication order.

## Events and projections

- Content capture emits locale-scoped `forum.topic.updated` /
  `forum.reply.updated` domain events and stores their sequence numbers with the
  snapshots. Initial locale/body inserts also emit a content-capture event.
- Status transitions to `open` / `approved` use the existing
  `forum.topic.status_changed` / `forum.reply.status_changed` journal events
  as publication evidence.
- The cutover emits explicit `change_scope=quote_content_snapshot` events; it
  does not claim that old revisions were historically reconstructed.
- Snapshot and mapping tables are authoritative owner state, not caches.
- Content updates that change a quoteable version advance the relation revision
  mapping in the same transaction.
- Search, notifications and UI previews are downstream projections and do not
  authorize historical quote resolution.

## Failure semantics

- Missing mapping, missing publication evidence, invalid stored rich text, mismatched
  tenant/target/locale, unavailable audience facts or revoked current access all
  return the same privacy-safe unavailable result.
- Persistence failures roll back the content/relation write and its snapshot/admission.
- No degraded mode may substitute current text or weaken current authorization.

## Migration and cutover

- Additive schema only; no rewrite of existing relation revisions.
- Capture the exact current body at cutover as a new snapshot and a new relation
  revision. Do not map the pre-cutover revision ID to that new snapshot.
- Historical pre-cutover relation revisions remain unavailable unless an exact
  mapping and publication proof already exists.
- New content/relation writes begin producing mapped snapshots after the migration
  and owner cutover.
- GraphQL, REST and Native adapters must switch to the canonical resolver before
  historical quote text is considered delivered.
- Rollback is refused once snapshot rows exist; immutable history must not be
  silently discarded.

## Alternatives considered

1. **Use the relation fingerprint to reconstruct text:** rejected; a digest does
   not retain the body and cannot establish a unique historical version.
2. **Read the latest topic/reply body:** rejected; it silently changes the text
   named by an older quote.
3. **Backfill from current status or approximate timestamps:** rejected; neither
   proves that the exact body was published.
4. **Use host `sys_events` as publication evidence:** rejected by the accepted
   Forum first-publication lifecycle decision.
5. **Put the body directly into every relation revision row:** not selected; a
   separate immutable content snapshot keeps body authority distinct from the
   relation projection and allows relation-only revisions to reuse an exact body.

## Verification

- SQLite and PostgreSQL migration tests prove tenant/target/locale mapping
  integrity, current-state cutover, append-only snapshots, event-backed
  publication admission and rollback protection.
- Owner tests cover exact locale, historical body after later edits, pending edits,
  publication approval, legacy unmapped revisions, no fallback, and revocation of
  target/parent access.
- Runtime tests prove UGC translation, import/fork/split and ordinary writes advance
  snapshots and relation mappings atomically.
- GraphQL, REST and Native contract tests prove all surfaces use the same resolver
  and return identical privacy-safe unavailable behavior.
- Run `cargo check -p rustok-forum` and the scoped SQLite/PostgreSQL quote-history
  suites before marking implementation complete.

## Consequences

- Historical quote text becomes a first-class, immutable Forum-owned read model.
- Existing quotes pinned to pre-cutover revisions remain unavailable until their
  source is explicitly updated to a new provable reference.
- Every body writer is covered by database capture triggers, including UGC and
  import paths that do not materialize mention relations.
- The public resolver must remain coupled to current target and parent audience
  authorization, even after a version has publication proof.
