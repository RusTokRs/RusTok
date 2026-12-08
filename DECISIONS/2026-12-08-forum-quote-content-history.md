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
   that exact tenant/target/locale. Automatic `unmaterialized` revisions copy the
   latest persisted user-mention, audience-mention and quote children without
   generating added-target events. The canonical relation service diffs against
   the latest persisted projection, including an inherited fork baseline, so only
   genuinely new mentions emit notifications. Unmaterialized revisions cannot
   satisfy fingerprint replay. Its later fingerprinted revision maps to the same snapshot.
6. Status-transition triggers append publication admission for the latest snapshot
   of every locale when a topic becomes `open` or a reply becomes `approved`.
   A body snapshot captured while already public is admitted against its own
   content event. Already admitted snapshots are not re-admitted.
7. RusToK is pre-release with no deployed project databases. Install the capture,
   mapping and publication guards in the initial Forum schema before any content
   is written. Do not add a historical backfill, synthetic publication event or
   compatibility cutover. Every persisted quote starts with a provable snapshot.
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
- Resolving an unmapped relation revision.
- Resolving a snapshot without publication proof.
- Inferring publication from the target's current status.
- Falling back to a different locale.
- Returning historical text after current target or parent access is revoked.
- Letting a transport bypass the canonical resolver or audience owner.

## Non-goals

- Replacing the existing topic/reply content-history model.
- Granting access to historical content solely because it was once published.
- Fabricating quote history or publication evidence.
- Changing the Forum first-publication event lifecycle or using host outbox events
  as durable history.
- Exposing the administrative revision-list API to ordinary readers.

## Data, transaction, and concurrency boundary

Administrative topic edits carry the source relation revision captured in the same localized read as the editable body. The owner checks that assertion under the source lock before persisting title/body or quote changes. `expected_source_revision_id` is an optional canonical decimal string: positive IDs assert the exact revision, `0` asserts absence of a target-locale revision, and omission makes no client assertion. The GraphQL field is `expectedSourceRevisionId`. Omission does not disable the existing preserve-snapshot transaction fence. The source assertion is not authorization, publication proof, or a revision token for unrelated topic metadata or tags. Reply-editor adoption remains pending.

A removal-only topic edit may send `remove_quote_revision_ids` (`removeQuoteRevisionIds` in GraphQL): a nonempty bounded set of positive canonical decimal target relation revision IDs, mutually exclusive with explicit quote replacement. The relation revision primary key identifies the target revision uniquely. The owner requires the exact existing source assertion, loads the attached set in that locale, rejects unknown or duplicate IDs and stale source revisions, subtracts only the requested references, and persists the result through the existing relation transaction and source CAS. This is a subtractive command intent, not another relation store or authorization path. Historical source revisions and quote-content snapshots remain immutable.

- Content event, content snapshot, relation revision and mapping are captured in
  the same database transaction as the body insert/update.
- Status event and publication admission commit atomically with the status
  transition.
- Database constraints bind tenant, target kind, target ID and locale to both the
  relation revision and content snapshot.
- Snapshot, mapping and publication rows are append-only and deletion-restricted.
- At snapshot insertion, the content event must match the exact live localized
  title/body, expected change scope and actual nondeleted owner status. A new
  transition admission must name the latest genuine status transition to the
  live public owner state. These are write-time checks, not read-time checks
  against historical content. The Forum database writer remains trusted; the
  journal is not a cryptographic proof against privileged database tampering.
- The tenant/target/locale identity of a localized source row is immutable.
  A new localized identity is inserted and captured, never produced by rekeying
  an existing source row in place.
- A fork creates new reply identities and captures only their actual initial
  localized body with the current source relation projection. The original
  historical quote revisions and their admission evidence remain on the source.
  The fork receipt records current projection provenance; existing quote targets
  remain unchanged. No historical publication is synthesized for the new identity.
  Split and merge retain reply identities and therefore retain quote history.
- Quote resolution is a read operation; it does not repair or mutate history.
- The current target/parent Read, tombstone and non-public status gate is
  shared by new quote-link admission and historical resolution. Existing
  links may survive ordinary edits but cannot authorize a read. Deleted targets
  and deleted parents are unavailable even to moderators.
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
- Content-capture events record the exact locale and the owner status at capture.
  Publication evidence must match that status, or a later public transition for
  which the pinned snapshot was the latest version in its locale.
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

- Initial schema only: install capture before the first topic/reply write.
- No existing-data migration or backfill is required or supported.
- Reject missing mappings and missing publication evidence; never infer or
  reconstruct a historical revision from current content.
- GraphQL, REST and Native adapters must switch to the canonical resolver before
  historical quote text is considered delivered.
- Rollback is refused once snapshot rows exist; immutable history must not be
  silently discarded.

## Transport contract

- GraphQL storefront query: `forumQuoteContent`.
- GraphQL owner query: `forumQuoteContentOwner`.
- REST storefront read: `GET /api/forum/quotes/{target_kind}/{target_id}/{revision_id}?locale=...`.
- REST owner read: `GET /api/forum/quotes/{target_kind}/{target_id}/{revision_id}/owner?locale=...`.
- Leptos Native Server functions and native Rust callers use the public
  `ForumQuoteContentReadService` methods; no separate native resolver is permitted.
- Every surface returns the same exact snapshot and privacy-safe unavailable
  result. Reply reads require both reply and parent-topic Read authority.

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

- SQLite source tests prove exact snapshot mapping/publication admission and that
  automatic content revisions preserve user mentions, audience mentions and quote
  links without adding duplicate mention events.
- The GraphQL SDL regression proves both quote-content query fields are registered.
- Full current-audience resolver tests (including pending/approved/closed/archived,
  wrong locale, foreign tenant and parent-read revocation), PostgreSQL runtime tests,
  REST/OpenAPI contract tests and Native authorization tests remain required.
- Run `cargo check -p rustok-forum` and the scoped SQLite/PostgreSQL quote-history
  suites before marking implementation complete. These checks were not run in this
  session.

## Consequences

- Historical quote text becomes a first-class, immutable Forum-owned read model.
- Every quote reference must identify a provably published snapshot from the
  first write; an unmapped revision fails closed.
- Every body writer is covered by database capture triggers, including UGC and
  import paths that do not materialize mention relations.
- The public resolver must remain coupled to current target and parent audience
  authorization, even after a version has publication proof.

### Exact historical read transport and editor preview

Both `forumQuoteContent` and `forumQuoteContentOwner` take the exact `revisionId` as a positive canonical decimal `String` and return `revisionId` and `snapshotId` as decimal strings. The database and owner service retain positive i64 identifiers. The admin topic editors request the saved target identity and target locale, never the active editor locale or a latest revision; the owner resolver retains current target/parent Read and audience checks. A preview is an ephemeral, separately fetched title/plain-text projection, not draft content, and opening it again requires a fresh authorized read. Live revocation while a preview remains open is not yet implemented. REST and new-reference write identifiers are separate pending cutover surfaces.
