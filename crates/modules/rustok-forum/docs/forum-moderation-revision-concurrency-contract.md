# Forum moderation revision concurrency contract

Status: supervised / targeted PostgreSQL CI pending.

## Overlap construction

In `moderation_revision_concurrency_postgres`, the Forum test owns a
disposable, unique template0 database acquired through rustok-test-utils.
All independent editor, observer and moderation pools are registered and
single-session. An explicit `RUSTOK_FORUM_TEST_DATABASE_URL` must name the
disposable admin database; selecting the ignored test without it fails.
The old schema fixture stays only for the not-yet-migrated Forum tests.

Hold an uncommitted real subject content edit. Poll the actual Moderation
adapter in a pinned future in the fixture worker, concurrently observe the
`owner_operation_receipts` processing row, and query PostgreSQL's
`pg_blocking_pids` for the exact editor PID blocking the application PID.
Only then commit and await the same future. This proves a real database
lock wait without a detached task or treating an elapsed sleep as evidence.
The fixture worker's unwinding or cancellation drops all futures and
transactions before supervised cleanup.

## Safe PostgreSQL outcomes

The overlapping attempt must fail-closed with either a revision conflict or
a retryable storage/serialization conflict; a subsequent delivery with the
same stale reviewed revision and a fresh decision UUID must consistently
return the non-retryable semantic conflict.

- Topic lock assertions: the new localized title and incremented revision
  remain; the old reviewed revision cannot permanently lock the topic.
- Reply hide assertions: the edited body, approved status, public counters
  and revision remain exact and no tenant-scoped status-change event exists.

Exact UGC translation is a content writer under the same lock hierarchy:
category scope, SQLite writer reservation where applicable, parent topic and
solution scope for replies, then subject/revision and parent revalidation.
The PostgreSQL regression holds each earlier scope independently, verifies
lock-timeout rollback and unchanged revision, then retries the same proposal
after releasing the locks.

## Scoped verification

```sh
RUSTOK_FORUM_TEST_DATABASE_URL='<disposable PostgreSQL admin URL>' \
  cargo test --locked -p rustok-forum --test moderation_revision_concurrency_postgres -- --ignored --exact postgres_concurrent_content_edits_fence_topic_lock_and_reply_hide
node scripts/verify/verify-forum-moderation-revision-concurrency-postgres.mjs
```

The existing Forum/Moderation profile requires the actual PostgreSQL case.
No broad Forum suite or full server build is implied.
