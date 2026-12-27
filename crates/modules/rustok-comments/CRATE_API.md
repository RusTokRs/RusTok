# rustok-comments / CRATE_API

## Public surface

Deliberate public modules and exports:

- `dto`: Owner DTOs, request/response models (`CommentRecord`, `CommentListItem`, `CreateCommentInput`, `UpdateCommentInput`, etc.)
- `error`: `CommentsError`, `CommentsResult`
- `module`: `CommentsModule` implementation of `RusToKModule` and `MigrationSource`
- `rustok-comments-ports`: published transport-neutral DTOs and `CommentsThreadPort`; owner `ports` re-exports the same contract and implements `in_process_comments_thread_port`.
- `remote`: Wire requests and transport bridges (`CommentsThreadRequest`, `CommentsThreadTransport`, `RemoteCommentsThreadPort`)
- `services`: `CommentsService`
- `tcp_auth`, `tcp_channel`, `tcp_delegation`, `tcp_server`, `tcp_transport`: TCP transport and delegation adapters (optional feature)

Native `CommentsService` callers supply the admitted `rustok_api::StorageScope`.
The public owner contract uses the existing `PortContext` and DTO schemas.
The storage adapter supplies the physical partition key during inserts.

## Platform Capability Bindings
- `CommentsModule` implements `rustok_core::module::RusToKModule` and `MigrationSource`.
- Declared as `ModuleKind::Optional`.
- Self-check returns `HealthStatus::Healthy`.
- Slug: `comments`.
- Permissions: `Resource::Comments` with `Action::Create`, `Read`, `Update`, `Delete`, `List`, `Moderate`, `Manage`.
- Event listeners: registers `CommentTargetDeletionHandler` handling `DomainEvent::TargetDeleted`.

## Domain Collaborations
- Serves as canonical storage owner for blog comments and opt-in non-forum discussion surfaces.
- Implements `CommentsThreadPort` provider boundary for cross-module comment access.
- Uses `rustok-content-richtext` for the fixed Comment profile and `rustok-api::locale` for fallback, without the Content runtime.
- Publishes comment lifecycle events through the supplied transactional Events writer.
- Distinct from `rustok-forum`: does not share tables or domain logic with forum topics/replies.

## Minimum Contract Set

### Input DTOs/Commands
- `CreateCommentInput`: requires valid target type, non-nil target ID, optional parent comment ID, and valid rich text document conforming to the comment profile.
- `UpdateCommentInput`: observed revision, locale, and optional updated rich text for the separately selected comment.
- `SetCommentStatusRequest`: observed revision, optional fallback locale, and one of `Pending`, `Approved`, `Spam`, or `Trash`.
- `ListCommentsFilter`: requested locale and page for a target selected separately by type and ID.
- `ListThreadsFilter`: pagination and optional target type, thread status, and comment status filters within the supplied tenant.
- `GetThreadDetailFilter`: selected thread ID, locale and optional fallback locale, and comment page.
- Read pages are one-based; zero selects the first page and zero page size becomes one. Public pages clamp page size to 100. If the resulting SQL limit or offset exceeds the signed 64-bit range, the owner returns validation rather than issuing the query (port code `comments.validation`).

### Domain Invariants
- Comments owns a positive `comments.revision` BIGINT: creation starts at 1; body changes, moderation transitions and soft deletion advance it under the owner mutation lock. Identical body/status requests are no-ops only after revision admission. Live reads expose the owner revision. Status and update commands require the exact positive expected revision, and reviewed deletion requires it too. Only a trusted system compensation may omit the delete revision; a user cannot bypass CAS. All three operations use thread-before-comment locking with a SQLite write fence, and exact terminal replay bypasses new CAS.
- Comment position allocation is strictly transactional: the bound create command serializes on the thread and allocates the next monotonic position.
- Unique constraint on `(thread_id, position)` prevents gap/race duplications.
- Thread identity uniqueness: `(tenant_id, target_type, target_id)` has persistent identity locks preventing duplicate threads.
- Rich text validation: accepts only `RichTextDocument` within the comment profile (`comment` schema).
- Closed threads reject new comment creation.
- Non-moderators cannot set status directly to `Spam` or `Trash`.

- Comments owns a positive `comment_threads.status_revision` BIGINT. It starts at 1, advances only on open/close transitions and is checked under the thread writer fence before any transition or no-op. Counter refresh is independent. The owner port binds thread ID, status and reviewed revision to the actor-scoped receipt; exact replay returns the original summary. Native thread status commands send the reviewed revision through the selected owner port and share the retained moderation journal.

### Events / Outbox Side Effects
- Outbox events: comment created, comment updated, comment deleted, comment status changed. The published payloads remain unchanged and do not yet carry the owner revision. The [revision authority cutover](../../../DECISIONS/2026-12-04-comment-revision-authority.md) is in progress.
- Inbound event handling: listens for `DomainEvent::TargetDeleted` and cleans up associated comment threads.
- Durable idempotency receipts for `CommentsThreadPort` write operations: fence the current lease before domain writes; do not finalize or release a lease after an unconfirmed rollback. Moderation rechecks authority before replay and locks the thread before the live comment, including no-op requests.

### Errors / Failure Codes
- `CommentsError::NotFound`: requested thread or comment not found.
- `CommentsError::Validation`: invalid input, empty target type, nil IDs, invalid rich text.
- `CommentsError::Forbidden` / `PermissionDenied`: operation not permitted for current actor/role.
- `CommentsError::ThreadClosed`: attempts to add comments to a closed thread.
- `CommentsError::Database`: underlying persistence failure.
- `CommentsError::Conflict`: thread identity conflict.

### Moderation principal

User moderation uses the authenticated user actor, including signed TCP
delegation bound to the complete status request. The Comments owner enforces
its own moderation permission before receipt admission/replay and uses that
principal for the transactional status-change event. A service bearer does not
authorize user-claimed moderation in the standard delegating resolver. Explicit
system moderation remains a separate service-authority operation. Runtime
acceptance of the new user path remains pending.

The status-command error code `comments.moderation_rejected` certifies a
failed receipt for the exact authenticated command; it is not a synonym for
nonretryable errors. A failed receipt write is uncertain, and a later retry
must retain the same idempotency key. The original domain failure remains
in the durable receipt; the port preserves its error kind.

### Comment command recovery

The port's read-only recovery operation accepts the exact original command,
actor context, comment ID and expected target type. It never admits or reclaims
work. The remote transport authenticates the original write authority class
and binds the recovery shape in the signed request. Successful update and
moderation recovery checks target identity; deletion receipts now store target
and author identity atomically with deletion. Older null receipts can recover
only with a surviving tombstone proving the identity. Update/delete replay
checks current permission, and owned-scope replay checks the author. A missing
or unfinished receipt is not permission to mutate. A provider that lacks the
recovery implementation returns explicit unavailability rather than dispatching
a write. Runtime verification is pending.
