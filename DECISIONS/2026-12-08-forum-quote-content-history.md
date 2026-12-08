# Forum quote references pin immutable localized content snapshots with publication proof

- Date: 2026-12-08
- Decision status: Proposed
- Implementation status: Not started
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

**Proposed architecture:**

1. Keep `forum_relation_revisions.revision_id` as the stable quote-reference
   identity. Do not reinterpret it as a content revision ID.
2. Add immutable, tenant-scoped localized content snapshots containing the exact
   canonical serialized discussion body, target kind, target ID, locale and creation
   time.
3. Add an immutable mapping from each quoteable relation revision to exactly one
   content snapshot. The mapping must match tenant, target kind, target ID and locale.
   Relation-only edits may reuse the same content snapshot when the body is unchanged.
4. Add an immutable publication-admission record for a content snapshot. It must
   reference the exact `forum_domain_events.sequence_no` that proves the target's
   publication lifecycle admission:
   - topics: `forum.topic.created` with a public status or
     `forum.topic.status_changed` with a public `new_status`;
   - replies: `forum.reply.created` with `approved` status or
     `forum.reply.status_changed` with `approved` `new_status`.
   Admission is written in the same transaction that captures or publishes the
   corresponding content version. A pending edit is not admitted until its
   publication transition is recorded.
5. Every body writer must atomically capture the exact localized body and advance
   the relation-revision mapping. This includes normal topic/reply writes, import,
   fork/split, exact UGC translation application and lifecycle restore/approval
   paths. A writer that cannot preserve or materialize the relation projection must
   fail closed rather than create a misleading quote version.
6. New quote references require a matching relation-revision mapping, publication
   admission and current target Read authority. Reply targets additionally require
   current parent-topic Read authority and the canonical topic audience decision.
7. A public historical resolver returns only the exact mapped locale/body, verifies
   its publication admission, then rechecks current target and parent visibility.
   It never falls back to another locale or to the current body.
8. Existing relation revisions without an exact mapping and publication proof remain
   unavailable. Do not backfill them from current content, infer publication from
   current status, reverse a fingerprint, or guess from timestamps. Existing exact
   references remain preservable but are not rendered when their history is
   unprovable.

## Sources of truth and ownership

- `rustok-forum` owns relation revisions, localized content snapshots, their
  mapping, publication-admission records and the public quote resolver.
- `forum_domain_events` remains the canonical immutable publication journal.
- Topic/reply current rows and audience policies remain the current-visibility
  authority; publication history does not grant current access.
- GraphQL, REST and Native APIs are adapters over the same Forum quote-read owner.
  No transport may resolve quote bodies independently or apply locale fallback.

## Invariants

### Allowed states

- A relation revision with an exact snapshot mapping and publication admission can
  be resolved only while current target access also succeeds.
- A relation-only revision may map to an existing exact body snapshot.
- A content revision that becomes public after moderation receives admission only
  after the publication transition is durably recorded.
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

- Snapshot creation, relation-revision mapping, relation projection writes and
  publication admission commit atomically with the owning content/relation write.
- Database constraints bind mapping rows to the same tenant, target and locale as
  both the relation revision and content snapshot.
- Publication admission references a Forum domain-event sequence and is append-only.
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
- Time: publication evidence uses the immutable event sequence, not timestamp
  ordering heuristics.

## Events and projections

- `forum_domain_events` is the only durable publication-history journal.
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
- Do not backfill old rows unless an independent, exact body and publication proof
  exists. The initial cutover deliberately leaves unprovable legacy revisions
  unavailable.
- New content/relation writes begin producing mapped snapshots after the migration
  and owner cutover.
- GraphQL, REST and Native adapters must switch to the canonical resolver before
  historical quote text is considered delivered.
- Rollback must not delete snapshots or admission evidence after they have become
  referenced by committed quote relations.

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

- SQLite and PostgreSQL migration tests prove tenant/target/locale mapping integrity,
  append-only snapshots, event-backed publication admission and rollback safety.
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
- Some legacy quote references will remain unavailable rather than displaying
  potentially incorrect text.
- Every content writer must participate in snapshot/relation revision admission;
  UGC and import paths require particular care.
- The public resolver must remain coupled to current target and parent audience
  authorization, even after a version has publication proof.
