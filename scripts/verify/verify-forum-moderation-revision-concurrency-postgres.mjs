import fs from "node:fs";

const test = fs.readFileSync(
  "crates/modules/rustok-forum/tests/moderation_revision_concurrency_postgres.rs",
  "utf8",
);
const fixture = fs.readFileSync(
  "crates/modules/rustok-forum/tests/support/postgres.rs",
  "utf8",
);
const docs = fs.readFileSync(
  "crates/modules/rustok-forum/docs/forum-moderation-revision-concurrency-contract.md",
  "utf8",
);
const adapter = fs.readFileSync(
  "crates/modules/rustok-forum/src/moderation_subject.rs",
  "utf8",
);

function requireText(source, needle, message) {
  if (!source.includes(needle)) throw new Error(message);
}

const platformWriterSource = fs.readFileSync("crates/libs/rustok-api/src/bound_table.rs", "utf8");
const writerStart = platformWriterSource.indexOf("pub async fn begin_storage_write(");
const writerEnd = platformWriterSource.indexOf("\n///", writerStart);
const platformWriter = writerStart < 0 ? "" : platformWriterSource.slice(writerStart, writerEnd);
for (const marker of ["SqliteTransactionMode::Immediate", "IsolationLevel::ReadCommitted", "db.begin_with_options(options)"]) {
  requireText(platformWriter, marker, `canonical storage writer is missing ${marker}`);
}

for (const marker of [
  "postgres_concurrent_content_edits_fence_topic_lock_and_reply_hide",
  "topic_translation_edit_fences_permanent_lock",
  "reply_body_edit_fences_hide_application",
  "with_owned_postgres_forum_db",
  "ForumModerationSubjectAdapterFactory::topic()",
  "ForumModerationSubjectAdapterFactory::reply()",
  "UPDATE forum_topic_translations SET title",
  "UPDATE forum_reply_bodies SET body",
  "wait_for_processing_receipt",
  "owner_operation_receipts",
  "status == \"processing\"",
  "assert_application_waits_while_edit_owns_revision",
  "postgres_backend_pid",
  "Box::pin(application_call",
  '#[ignore = "requires an explicitly disposable PostgreSQL admin URL"]',
  "forum.moderation_subject_revision_conflict",
  "forum.moderation_database_unavailable",
  "ModerationDecisionEffectAction::Lock",
  "ModerationVisibilityState::Hidden",
  "reviewed_revision + 1",
  "assert_public_reply_accounting",
  "count_reply_status_events",
]) {
  requireText(test, marker, `Forum moderation concurrency contract is missing ${marker}`);
}

for (const marker of [
  "with_postgres_databases_from_template0",
  "owner.connect_single_session()",
  "SELECT pg_backend_pid() AS pid",
  "SELECT $1 = ANY(pg_blocking_pids($2)) AS blocked",
  "wait_for_postgres_blocker(observer, application_pid, edit_pid)",
  "tokio::select!",
]) {
  requireText(fixture, marker, `Forum supervised concurrency fixture is missing ${marker}`);
}
for (const forbidden of ["tokio::spawn", "PostgresForumTestDb::setup", ".cleanup().await"]) {
  if (test.includes(forbidden)) throw new Error(`Forum concurrency target bypasses supervised lifetime: ${forbidden}`);
}

for (const marker of [
  "begin_storage_write(&self.db)",
  "FOR UPDATE",
  "forum.moderation_subject_revision_conflict",
  "reviewed_revision != command.subject.revision",
  "idempotency::admit",
  "APPLY_MODERATION_DECISION_OPERATION",
]) {
  requireText(adapter, marker, `Forum moderation adapter concurrency invariant is missing ${marker}`);
}

for (const marker of [
  "Overlap construction",
  "Safe PostgreSQL outcomes",
  "owner_operation_receipts",
  "same stale reviewed revision",
  "Topic lock assertions",
  "Reply hide assertions",
  "fail-closed",
  "cargo test --locked -p rustok-forum --test moderation_revision_concurrency_postgres",
]) {
  requireText(docs, marker, `Forum moderation concurrency handoff is missing ${marker}`);
}

console.log("Forum moderation revision PostgreSQL concurrency source guard passed");
