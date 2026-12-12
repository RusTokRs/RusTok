# rustok-blog-cli / CRATE_API

## Platform Capability Bindings
- Implements `CommandProvider` from `rustok-cli-core` for Blog module CLI operational commands.
- Uses `rustok-blog` and the shared CLI runtime. Standalone publication resolves the PostgreSQL journal or local Outbox writer and requires the selected distribution's transaction-bound Modules admission.

## Domain Collaborations
- Collaborates with `rustok-blog` services for scheduled post publication, preview token cleanup and authoritative comment-count reconciliation through the host Comments port.
- Dispatched by platform operator tooling and CLI runners.

## Public surface
- `pub struct BlogCommandProvider`: Command provider implementing `CommandProvider` trait for `blog` namespace (`publish-scheduled`, `cleanup-tokens`, `reconcile-comment-counts`).
- `pub fn command_provider(runtime: &RuntimeComposition) -> Box<dyn CommandProvider>`: Registration factory.
- `PublishScheduledOptions` and `parse_publish_scheduled_options` provide typed options for scheduled publishing.
- `CleanupTokensOptions` and `parse_cleanup_tokens_options` provide typed options for preview token cleanup.
- `ReconcileCommentCountsOptions` and `parse_reconcile_comment_counts_options` provide a required tenant, optional post-ID cursor and bounded limit for count repair.
- Reconciliation outcomes include each changed post ID, previous count and authoritative count for operator review.

## Minimum Contract Set

### Input DTOs/Commands
- `blog publish-scheduled`: Command publishing due scheduled blog posts (accepts `--limit`, `--tenant-id`, `--dry-run`, `--cursor`); the limit bounds attempts across all selected tenants, not only successes. Persist the returned `next_cursor` across invocations, including incomplete outcomes; null ends the sweep. Cursors must match the original tenant scope and cannot be used with dry-run.
- `blog cleanup-tokens`: Command removing expired preview tokens (accepts `--limit`, `--tenant-id`, `--dry-run`); a shared deletion budget (default 100, maximum 1000) is split into owner-bounded batches. On interruption, exit code 1 retains confirmed `deleted_count` and the `interruption` description.
- `blog reconcile-comment-counts`: Bounded, cursor-based repair of persisted Blog public comment counts from the host-composed Comments owner port (requires `--tenant-id`; accepts `--after-post-id`, `--limit`, `--dry-run`; page size defaults to 100 and is capped at 100).
  The result includes each changed post ID, previous count, authoritative count and the next cursor.

### Domain Invariants
- Bounded batch operations enforced (`DEFAULT_LIMIT`, `MAX_LIMIT`).
- Preserves structured outcome logs and machine-readable data.
- Conflicting or invalid UUID aliases are rejected before runtime admission; both spellings must resolve to the same UUID when supplied together.
- Tenant isolation respected: commands operate either per explicitly specified tenant or iteratively across distinct tenants with pending work.
- Dry-run mode evaluates and reports pending actions without executing mutations or emitting events.

### Events / Outbox Side Effects
- Publishing scheduled posts emits canonical `BlogPostPublished` events through the selected `TransactionalEventBus`.
- Preview token cleanup deletes expired token rows without side effects on post content.
- Comment count reconciliation reads only through CommentsThreadPort, updates Blog-owned counts without changing post business version or `updated_at`, and emits a targeted Search reindex only when the count changes.

### Errors / Failure Codes
- Option validation, runtime admission and initial tenant discovery errors map to typed `CliCoreError` outcomes. Scheduled publication execution returns a structured nonzero `CommandOutcome` for unconfirmed attempts or an interrupted scan, retaining committed post IDs and the actual processed-tenant count.

