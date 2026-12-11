# Crate API: rustok-comments-admin

## Public surface

### UI Components
- `CommentsAdmin`: Root Leptos administration component for comments moderation workspace.

### Core
- Moderation state management, filtering, and rich-text presentation models.
- Request structures:
  - `CommentThreadsRequest`: Thread list query filters (`page`, `per_page`, `target_type`, `thread_status`, `comment_status`).
  - `CommentThreadDetailRequest`: Thread detail query filters (`thread_id`, `locale`, `page`, `per_page`).
  - `SetThreadStatusCommand`: Thread status command (`thread_id`, `status: CommentThreadStatus`, `expected_revision`).
  - `SetCommentStatusCommand`: Comment status command (`comment_id`, `status: CommentStatus`, `locale`).
- View models:
  - `CommentThreadListItemViewModel`: Formatted thread list row projection (`id`, `target_label`, `status_label`, `comment_count`).
  - `CommentThreadDetailViewModel`: Header detail projection (`target_label`, `status`, `status_label`, `comment_count`).
  - `CommentRowViewModel`: Moderation row projection (`id`, `author_id`, `created_at`, `body: RichTextView`, `status`, `status_label`, `requested_locale`, `effective_locale`).
- Query intent helpers:
  - `comments_admin_select_thread_query_intent(thread_id)`: Generates push route query intent.
  - `comments_admin_locale_query_intent(locale)`: Generates replace or clear route query intent.

### Transport
- `CommentsAdminTransportError`: Typed transport error wrapping `ServerFn(String)`.
- `CommentThreadsPayload`: Paginated thread payload (`items: Vec<CommentThreadSummary>`, `total: u64`).
- `CommentsAdminTransportPath`: Active transport path indicator (`NativeServer`).
- Native server adapter executes both comment and thread status commands through the host-selected `CommentsThreadPort`; thread reads use `CommentsService`.

## Platform Capability Bindings
- Fluid Frontend Architecture (FFA) administration package for `rustok-comments`.
- Native server functions integration via `HostRuntimeContext`. Comment moderation requires the shared `Arc<dyn CommentsThreadPort>`; no direct-service fallback is allowed.
- Rich-text comment content rendering via `rustok_ui_leptos::RichTextHtml`.
- Internationalization via `rustok-ui-i18n`.

## Domain Collaborations
- Collaborates with `rustok-comments` backend service for comment moderation actions.
- Integrates with content owner modules (e.g., `rustok-blog`) referencing comment threads.

## Minimum Contract Set

### Input DTOs/Commands
- `CommentsAdmin`: Entrypoint moderation view component.
- `CommentThreadsRequest`: Validated pagination and filter bounds (`DEFAULT_PAGE_SIZE = 20`, `MAX_PAGE_SIZE = 100`).
- `CommentThreadDetailRequest`: Validated thread ID and locale bounds.
- `SetThreadStatusCommand`: Validated non-nil thread UUID, target status and positive expected revision.
- `SetCommentStatusCommand`: Validated non-nil comment UUID, positive expected revision, status, and locale. `RetainedModeration` additionally binds a non-nil command UUID, tenant/actor scope and fallback locale.

### Domain Invariants
- Moderation operations bind authenticated tenant/actor to the exact retained command and preserve audit integrity. IndexedDB storage is per tenant/actor and browser origin; exact predecessor admission and deletion are atomic, retries retain the original command ID, expected revision, status and locale. Only owner success or confirmed `comments.moderation_rejected` / `comments.moderation_stale_revision` clears the journal. Attempt-local errors remain unresolved. Stale detail keys and late replies cannot dispatch or clear a newer attempt.
- Zero business logic inside UI view layer; pure state mapping in `core`.
- Comment content sanitized and rendered via typed rich text projections (`RichTextView`).
- Native-only comments admin transport exception documented and strictly preserved.
- Pagination bounds enforced (`page >= 1`, `per_page` clamped to `[1, 100]`).
- Nil and invalid UUIDs rejected before server function dispatch.

### Events / Outbox Side Effects
- Comment moderation delegates lifecycle mutation and durable receipts to the Comments owner port. Thread-status commands use the same owner receipts and retained decision journal; they do not publish comment lifecycle events.

### Errors / Failure Codes
- `CommentsAdminValidationError`:
  - `EmptyThreadId`: Thread ID is empty or whitespace-only.
  - `InvalidThreadId`: Malformed UUID string.
  - `NilThreadId`: UUID is nil.
  - `EmptyCommentId`: Comment ID is empty or whitespace-only.
  - `InvalidCommentId`: Malformed UUID string.
  - `NilCommentId`: UUID is nil.
- `CommentsAdminTransportError`:
  - `ServerFn(String)`: Transport/execution error from server function invocation.
