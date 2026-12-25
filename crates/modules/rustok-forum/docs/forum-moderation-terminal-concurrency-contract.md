# Forum moderation terminal concurrency contract

Status: supervised / targeted PostgreSQL CI pending.

## Deterministic overlap

The fixture takes an explicitly disposable PostgreSQL admin URL
(`RUSTOK_FORUM_TEST_DATABASE_URL`) and acquires its own template0 database
through the shared supervisor. Every independent single-session connection
is registered. Selecting the ignored case without explicit configuration
fails; cleanup is owned by the supervisor.

The editor changes the reviewed body in an uncommitted transaction while
a real moderation adapter future is driven in the same fixture worker.
Observe its processing receipt and the exact editor backend blocking the
application backend in `pg_blocking_pids` before committing. There is no
detached application task on failure, panic or cancellation.

## RejectPublication race

The old reviewed revision cannot reject the concurrently edited approved
reply. No partial effect may change status, deletion state, counters,
revision or tenant-scoped public status events.

## Remove + accepted solution race

A stale Remove decision cannot discard the accepted solution, alter the
solution/user counters or hide the edited reply. Both the overlapping
decision and a fresh delivery against the same stale revision prove the
no-partial-effect guarantee. Retry must return the semantic
`forum.moderation_subject_revision_conflict`.

## Scoped verification

```sh
RUSTOK_FORUM_TEST_DATABASE_URL='<disposable PostgreSQL admin URL>' \
  cargo test --locked -p rustok-forum --test moderation_terminal_concurrency_postgres -- --ignored --exact postgres_concurrent_reply_edits_fence_reject_and_remove
node scripts/verify/verify-forum-moderation-terminal-concurrency-postgres.mjs
```

The existing Forum/Moderation profile requires the actual PostgreSQL case.
No broad Forum suite or full stock server build is implied.
