# rustok-comments

## Purpose

`rustok-comments` owns the generic comments domain for RusToK.
The portable `rustok-comments-ports` package owns the public DTOs and
`CommentsThreadPort`. Blog and CLI depend on that contract only; the owner
re-exports the exact same types, and only its native implementation owns SeaORM
status representations and persistence. The existing TCP wire contract is unchanged.

## Responsibilities

- Provide a dedicated storage boundary for classic comments outside the forum domain.
- Serve as the canonical storage owner for Blog comments and other opt-in classic non-forum comments.
- Keep `comments` separate from forum topics and forum replies.
- Implement the `CommentsThreadPort` provider boundary defined by `rustok-comments-ports`,
  while keeping persistence and domain services private to Comments.
- Publish the module-owned Leptos admin moderation UI crate `rustok-comments-admin`.
- Accept only `rustok-api::RichTextDocument` for comment writes, enforce the
  server-selected `rustok-content-richtext` `comment` profile, and return
  `RichTextView` plus server-derived plain text.
- Reuse shared locale fallback semantics from `rustok-api::locale` so comment reads match other localized content modules.
- Emit module-level entrypoint/error metrics and bounded read-path telemetry for the comments service surface.
- Enforce thread and moderation status rules in the service layer instead of treating them as storage-only fields.
- Full owner moderation queues (`list_comments_for_target`, `list_threads`,
  `get_thread_detail`) require Comments moderation/management authority; a
  generic Comments read/list grant cannot disclose pending, spam or trash.
  Direct `get_comment` grants access to the author or moderator only: the
  Comments owner cannot know whether another module's target is publicly
  visible, so consumers must use `list_public_comments_for_target` (approved
  only) plus their own target-visibility gate.
- Non-moderators may create only pending comments; pre-approval and spam/trash
  initial states require moderator authority.
- Own transactional comment position allocation and explicit thread counter refreshes below transport/service callers.
- Serialize first-thread creation by tenant/target identity without transport retries.
- Keep status-only and metadata-only thread updates out of the counter write path.
- Repair historical counters and positions through append-only PostgreSQL/SQLite migrations and enforce unique `(thread_id, position)` storage.

## Durable port idempotency

All write operations exposed through CommentsThreadPort use a durable owner-operation receipt. The receipt remains scoped to the tenant, Comments owner, operation and caller idempotency key, and its request identity additionally includes the authenticated PortContext.actor plus the exact request payload. A terminal replay therefore cannot cross users or service actors inside the same tenant, while retries from the same principal replay the original committed result. Every port mutation fences the active receipt lease inside its transaction before owner-row writes. Only a domain failure with a confirmed rollback may become a terminal error receipt. Receipt completion errors remain retryable; an unconfirmed rollback leaves the lease fenced for recovery. Moderation checks current authority before replay. User moderation through Blog and TCP retains the authenticated user and permission ceiling; signed delegation covers status changes and the owner records that actor in the receipt and transactional event. System moderation remains an explicit service-authority path. For retryable failures (including temporary unavailability and an uncertain commit), the Comments port uses Outbox's lease- and status-fenced `release_retryable` command: a command can be retried with the original key, and no already-completed receipt may be removed.

## Public read consistency

Public comment pages read the canonical Comments database directly through the
owner port. Thread identity, approved membership, total and localized bodies
share one read snapshot (PostgreSQL repeatable-read/read-only, SQLite read
transaction). A short first page avoids a separate count query; a later
empty page retains the actual total. Rich-text projection runs after the
transaction ends. No event, delivery queue, or Blog projection is needed to
serve the current owner page.

## Durable comment revision authority

The [owner revision decision](../../../DECISIONS/2026-12-04-comment-revision-authority.md)
establishes `comments.revision` as a positive, monotonic BIGINT. Creation starts
at 1. Body changes, moderation transitions and soft deletion advance the
revision under the tenant-scoped comment row lock in the owner transaction.
An identical body or unchanged status is a no-op. Exhaustion aborts the
mutation; existing rows receive revision 1 as a new baseline, not a
reconstructed history.

The native admin moderation endpoint requires the host-composed transactional
writer; missing writer fails before mutation. The low-level transactional
create/delete commands own publication when configured, rather than depending
on their response wrappers. Delete and moderation acquire the tenant thread lock before the live comment lock and read the event identity from locked owner state. Moderation takes a real thread write fence on SQLite as well as PostgreSQL, including identical-status requests.

Publication uses only the host-selected Events capability
(`rustok_core::events::TransactionalEventBus`), not an Outbox-specific
publisher. Events selects the delivery profile; Comments must not select,
construct or fall back to Outbox or Iggy. The owner-operation receipt API
remains a separate storage dependency pending the platform's independent
receipt lifecycle cutover.

## Known Limitations / Pending Implementation

The revision is Comments-owned; Blog consumes it only as a moderation command
precondition, never as a cross-module causal frontier. The moderation queue
reads comment status, revision and localized body from one read snapshot. The
status/update ports and reviewed delete require the exact expected revision
and compare it under the common thread-before-comment lock before even a no-op.
Single-comment detail reads now also use one snapshot. Only trusted system
compensation may omit the delete revision; its existing receipt fingerprint is
preserved. Receipt replay bypasses fresh CAS;
revision conflicts do not publish lifecycle events. The standalone Comments
admin uses the selected durable owner port for comment status changes; legacy
successful receipts may omit the revision, never fabricate one. Thread open/close
uses the host-selected durable owner port in the standalone admin. The owner port now supports actor-bound thread receipts by exact thread ID, including signed user TCP calls. Both selectors acquire a
tenant-qualified SQL writer fence and require the reviewed positive
`status_revision` before admitting a transition or no-op. The revision starts
at 1 and advances only on real open/close transitions; counter refreshes do not
advance it. This protects against stale decisions on the same thread, including
ABA. Exact terminal receipt replay bypasses fresh CAS and returns the original summary. The admin retains the exact reviewed thread ID and command before dispatch in the shared per-principal IndexedDB journal. Stop old status writers before applying the forward migration;
downgrade and mixed old/new status writers are unsupported. The four existing lifecycle events are
invalidation signals only. Blog re-reads the authoritative approved,
non-deleted count through `CommentsThreadPort` and uses its own per-post
projection revision to fence concurrent reads. No second state event or
wire-schema/digest change is required. Remaining acceptance is the one-time
reconciliation of persisted Blog counts, PostgreSQL replay/concurrency/
retention/rollback evidence, and an explicit degraded-snapshot freshness
policy. The [Blog implementation plan](../rustok-blog/docs/implementation-plan.md#comment-projection-causal-ordering)
tracks the consumer work.

## Thread write invariants

`comment::ActiveModelBehavior` is the position owner for transactional insert
paths. It ignores a supplied position, serializes on the tenant thread row, and
allocates the next checked position. Direct/bulk bypasses remain protected by the
unique thread-position index.

`comment_thread::ActiveModelBehavior` has two owner responsibilities:

- on insert, it upserts and locks a persistent
  `comment_thread_identity_locks` row keyed by
  `(tenant_id, target_type, target_id)`, then checks for an existing canonical
  thread before the SQL INSERT;
- on an update that explicitly sets `comment_count`, it locks the thread row and
  recomputes the counter from comments with `deleted_at IS NULL`.

A concurrent first-thread creator therefore returns through the existing service
lookup fallback without aborting its PostgreSQL transaction on a unique violation.
Status and metadata updates leave the counter field unchanged.

`m20260723_000008_repair_comment_thread_counters` backfills counts, renumbers
positions, and creates the unique thread-position index.
`m20260723_000009_add_comment_thread_identity_locks` creates the persistent unique
identity-lock registry. Contract evidence lives in
`contracts/evidence/comments-thread-write-invariants.json`.

Executable targets contain SQLite coverage, a two-connection PostgreSQL
create/delete harness, and a separate two-service first-thread harness selected by
`RUSTOK_COMMENTS_TEST_DATABASE_URL`. Tests and source verifiers are written but
are not claimed as executed.

## Interactions

- Depends on `rustok-core` for module contracts and permission vocabulary.
- Uses `rustok-content-richtext` for shared richtext policy and `rustok-api::locale` for locale resolution; no Content runtime dependency.
- Stores canonical ProseMirror/Tiptap root JSON in owner-local localized body
  rows; locale remains row context and there is no content-format selector.
- Integrates with `rustok-blog` today.
- May back future opt-in non-forum discussion surfaces, but `rustok-pages` is not a default integration target.
- Must not become the storage backend for `rustok-forum`.
- `rustok-comments-admin` uses native Leptos `#[server]` functions directly over `CommentsService`; there is no GraphQL/REST fallback because the comments domain did not have a legacy transport surface of its own.
- `rustok-comments-admin` receives native DB access from `rustok_api::HostRuntimeContext`, not a host-wide `AppContext`.
- `rustok-comments-admin` keeps selected-thread and locale route-query normalization/write policy in its framework-agnostic core using shared `UiRouteQueryUpdate`, while the Leptos adapter only applies the prepared host updates.

## Consumer capability boundary

Comments is an independently enabled owner, not a required part of Blog lifecycle.
Blog may serve posts, categories, and tags with Comments absent. Blog owns whether its
post surface hides comments, exposes retained comments read-only, or permits new
writes; Comments owns threads, bodies, moderation, and retention. Disabling a Blog
comment surface never disables Comments for another consumer and never deletes
Comments-owned data. The former static `blog -> comments` edge is removed; the
remaining gap is the typed tenant Blog comment-surface policy governed by
[`docs/architecture/settings.md`](../../../docs/architecture/settings.md). Blog still
compile-links the Comments implementation crate, so reduced-build package decoupling
remains distinct from tenant lifecycle independence.

## Entry points

- `CommentsModule`
- `CommentsService`
- `CommentsThreadPort`
- `rustok-comments-admin`

## Docs

- [Public Contract Reference (CRATE_API.md)](./CRATE_API.md)
- [Module Architecture Contract](./docs/README.md)


The status-command port emits `comments.moderation_stale_revision` for a stale
revision and `comments.moderation_rejected` for other deterministic failures,
only for a confirmed failed receipt (committed after rollback, or replayed under current
moderation authority). Admission errors, permission loss, timeouts, failed
receipt finalization and unconfirmed rollback are not this terminal proof.
The original typed domain failure remains stored in the receipt.

Comment command recovery is a read-only receipt observation authenticated with
its original write authority. It compares the exact request fingerprint and
expected target type, and checks current permissions. New deletion receipts
persist target and author identity in the owner transaction; a legacy null
receipt needs a surviving tombstone for scoped recovery. The signed remote
request binds the recovery shape and original operation. Unfinished receipts
never authorize a new mutation on this path.
