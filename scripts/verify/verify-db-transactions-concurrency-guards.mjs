import fs from "node:fs";

const failures = [];

function requirePattern(source, pattern, message) {
  if (!pattern.test(source)) {
    failures.push(message);
  }
}

// Bound each check to its owning Rust method. A match from a different
// command (or from a test) must not satisfy the transaction guard.
function rustMethod(source, name) {
  const pattern = new RegExp(
    String.raw`^    (?:pub(?:\([^)]*\))? )?async fn ${name}\([\s\S]*?^    \}`,
    "m",
  );
  return source.match(pattern)?.[0] ?? "";
}

// ---------------------------------------------------------------------------
// CC-08.01 — Atomic Multi-Table Mutations & Outbox Dual-Write Hazards
// ---------------------------------------------------------------------------

// 1. rustok-blog: updating post, translations, channel visibility, and outbox event in single transaction
const blogCommands = fs.readFileSync(
  "crates/modules/rustok-blog/src/services/post/commands.rs",
  "utf8",
);
const blogEditorialCommands = fs.readFileSync(
  "crates/modules/rustok-blog/src/services/post/commands/editorial.rs",
  "utf8",
);
const blogEdit = rustMethod(blogCommands, "update_post_in_tx");
requirePattern(
  rustMethod(blogCommands, "update_post"),
  /self\.run_edit_command\(/,
  "CC-08.01: rustok-blog update_post must use the durable edit transaction owner",
);
requirePattern(
  rustMethod(blogEditorialCommands, "run_edit_command"),
  /let txn = match self\.db\.begin\(\)\.await[\s\S]*?\.update_post_in_tx\(\s*&txn,[\s\S]*?idempotency::complete\(\s*&txn,[\s\S]*?txn\.commit\(\)\.await/,
  "CC-08.01: rustok-blog edit must mutate the post, complete the receipt, and commit on the same transaction",
);
requirePattern(
  blogEdit,
  /self\.event_bus\s*\.publish_in_tx\(\s*txn,\s*tenant_id,\s*security\.user_id,\s*event,?\s*\)\s*\.await\s*\.map_err\(BlogError::from\)\?/,
  "CC-08.01: rustok-blog edit must publish its content event on the caller-owned transaction and propagate failure",
);

// 2. rustok-comments: comments, thread counter adjustments, and outbox events in single transaction
const commentsServices = fs.readFileSync(
  "crates/modules/rustok-comments/src/services.rs",
  "utf8",
);
requirePattern(
  commentsServices,
  /let txn = self\.db\.begin\(\)\.await\?;[\s\S]*?publish_comment_created_in_tx[\s\S]*?txn\.commit\(\)\.await\?/,
  "CC-08.01: rustok-comments must couple comment creation, counter updates, and outbox event in single transaction",
);
requirePattern(
  commentsServices,
  /event_bus\s*\.publish_in_tx\(\s*txn,\s*event\.tenant_id/,
  "CC-08.01: rustok-comments event bus must publish inside transaction",
);

// 3. rustok-tenant: tenant insert, default locale insert, and outbox event in single transaction
const tenantServices = fs.readFileSync(
  "crates/modules/rustok-tenant/src/services/tenant_service.rs",
  "utf8",
);
requirePattern(
  tenantServices,
  /let txn = self\.db\.begin\(\)\.await\?;[\s\S]*?TenantActiveModel[\s\S]*?TenantLocaleActiveModel[\s\S]*?self\.publish_event_in_tx\(&txn,[\s\S]*?txn\.commit\(\)\.await\?/,
  "CC-08.01: rustok-tenant create_tenant must atomically persist tenant, locale, and outbox event",
);

// 4. rustok-forum: topic merge multi-entity reconciliation in single transaction
const topicMerge = fs.readFileSync(
  "crates/modules/rustok-forum/src/services/topic_merge.rs",
  "utf8",
);
requirePattern(
  topicMerge,
  /let txn = self\.db\.begin\(\)\.await\?;[\s\S]*?reconcile_topic_merge[\s\S]*?txn\.commit\(\)\.await\?/,
  "CC-08.01: rustok-forum topic merge must atomically reconcile merge state within single transaction",
);

// ---------------------------------------------------------------------------
// CC-08.02 — TOCTOU Race Condition Guards & Concurrency Fencing
// ---------------------------------------------------------------------------

// 1. rustok-blog: optimistic locking / CAS version checking
requirePattern(
  blogCommands,
  /\.filter\(blog_post::Column::Version\.eq\(version\)\)/,
  "CC-08.02: rustok-blog update_post must guard concurrency with optimistic version CAS check",
);
requirePattern(
  blogCommands,
  /if result\.rows_affected != 1\s*\{\s*return Err\(BlogError::conflict\(/,
  "CC-08.02: rustok-blog must detect CAS version collision on zero affected rows",
);

// 2. rustok-comments: acquire the thread fence before the live comment.
for (const method of ["set_comment_status_in_tx", "delete_comment_record_in_tx"]) {
  requirePattern(
    rustMethod(commentsServices, method),
    /self\.lock_live_comment_in_tx\(\s*txn,\s*tenant_id,\s*candidate\s*\)\.await\?[\s\S]*?active\.update\(txn\)\.await\?/,
    `CC-08.02: rustok-comments ${method} must use the shared thread/comment fence before writing`,
  );
}
const liveCommentFence = rustMethod(commentsServices, "lock_live_comment_in_tx");
requirePattern(
  liveCommentFence,
  /comment_thread::Entity::update_many\(\)\s*\.col_expr\(\s*comment_thread::Column::UpdatedAt,\s*sea_orm::sea_query::Expr::col\(comment_thread::Column::UpdatedAt\),\s*\)\s*\.filter\(comment_thread::Column::TenantId\.eq\(tenant_id\)\)\s*\.filter\(comment_thread::Column::Id\.eq\(candidate\.thread_id\)\)\s*\.exec\(txn\)\s*\.await\?;\s*if fence\.rows_affected != 1/,
  "CC-08.02: rustok-comments must obtain a tenant-scoped SQLite thread writer fence and verify its row count",
);
requirePattern(
  liveCommentFence,
  /comment_thread::Entity::find_by_id\(candidate\.thread_id\)\s*\.filter\(comment_thread::Column::TenantId\.eq\(tenant_id\)\)\s*\.lock_exclusive\(\)\s*\.one\(txn\)[\s\S]*?comment::Entity::find_by_id\(comment_id\)\s*\.filter\(comment::Column::TenantId\.eq\(tenant_id\)\)\s*\.filter\(comment::Column::ThreadId\.eq\(thread\.id\)\)\s*\.filter\(comment::Column::DeletedAt\.is_null\(\)\)\s*\.lock_exclusive\(\)\s*\.one\(txn\)/,
  "CC-08.02: rustok-comments must lock the tenant thread before the live comment on the same transaction",
);

// 3. rustok-outbox: Postgres candidate polling must use FOR UPDATE SKIP LOCKED
const outboxRelay = fs.readFileSync(
  "crates/modules/rustok-outbox/src/relay.rs",
  "utf8",
);
requirePattern(
  outboxRelay,
  /\.lock_with_behavior\(LockType::Update,\s*LockBehavior::SkipLocked\)/,
  "CC-08.02: rustok-outbox relay must use LockBehavior::SkipLocked on PostgreSQL",
);

// 4. flex: durable generation row locking fence
const flexGuard = fs.readFileSync(
  "crates/modules/flex/src/attached_translation_guard.rs",
  "utf8",
);
requirePattern(
  flexGuard,
  /lock_attached_translation_schema_in_tx[\s\S]*?FOR UPDATE/,
  "CC-08.02: flex attached translation guard must acquire FOR UPDATE lock on cache generation row",
);

// 5. rustok-forum: reply exclusive locking
const forumReply = fs.readFileSync(
  "crates/modules/rustok-forum/src/services/reply.rs",
  "utf8",
);
requirePattern(
  forumReply,
  /query\.lock_exclusive\(\)\.one\(txn\)\.await/,
  "CC-08.02: rustok-forum reply service must use lock_exclusive on PostgreSQL",
);

// ---------------------------------------------------------------------------
// CC-08.03 — Soft Delete & Archive Discipline
// ---------------------------------------------------------------------------

// 1. rustok-comments: deleted_at filter on active queries
requirePattern(
  commentsServices,
  /comment::Column::DeletedAt\.is_null\(\)/,
  "CC-08.03: rustok-comments must filter out soft-deleted comments (DeletedAt.is_null()) on active queries",
);
// 2. rustok-comments: atomic delete comment and counter decrement in tx
requirePattern(
  commentsServices,
  /active\.deleted_at\s*=\s*Set\(Some\(Utc::now\(\)\.into\(\)\)\);[\s\S]*?self\.update_thread_counters_in_tx\(txn,\s*&thread,\s*-1,\s*None\)/,
  "CC-08.03: rustok-comments soft delete must atomically mark deleted_at and decrement thread counter in transaction",
);

// ---------------------------------------------------------------------------
// CC-08.04 — Non-Blocking Transaction Scope
// ---------------------------------------------------------------------------

// 1. rustok-auth bootstrap: a caller-owned transaction can already be
// open for atomic installer/RBAC composition. On the new-identity path,
// keep Argon2 on the blocking pool and ahead of tenant admission and INSERT.
const authBootstrap = fs.readFileSync(
  "crates/modules/rustok-auth/src/bootstrap.rs",
  "utf8",
);
const authCredentials = fs.readFileSync(
  "crates/modules/rustok-auth/src/credentials.rs",
  "utf8",
);
requirePattern(
  rustMethod(authBootstrap, "ensure_user_on"),
  /^        let name = match normalize_display_name(?:(?!lock_active_auth_tenant)[\s\S])*?^        let password_hash = match hash_password_async\(request\.password\.clone\(\)\)\.await[\s\S]*?^        if !crate::lock_active_auth_tenant\(db, request\.tenant_id\)[\s\S]*?let result = db\s*\.execute_raw\([\s\S]*?password_hash\.clone\(\)\.into\(\)/m,
  "CC-08.04: rustok-auth must hash a new bootstrap password before taking the tenant write fence and inserting the identity",
);
requirePattern(
  authCredentials,
  /pub async fn hash_password_async\(password: String\)[\s\S]*?CREDENTIAL_WORK\s*\.run\(move \|\| hash_password_admitted\(&password\)\)\s*\.await/,
  "CC-08.04: rustok-auth bootstrap hashing must use the bounded asynchronous credential worker",
);

// 2. rustok-auth cli: hash_password must precede db.begin()
const authCli = fs.readFileSync(
  "crates/modules/rustok-auth/cli/src/lib.rs",
  "utf8",
);
requirePattern(
  authCli,
  /let client_secret_hash = hash_password\(&client_secret\)[\s\S]*?let transaction = db\.begin\(\)\.await/,
  "CC-08.04: rustok-auth cli must hash client secret before beginning database transaction",
);

// 3. rustok-blog: schedule validation uses the locked post status; it
// must happen before the update, not on an unlocked preflight snapshot.
requirePattern(
  blogEdit,
  /Self::lock_post_in_tx\(txn, tenant_id, post_id\)\.await\?[\s\S]*?let now = chrono::Utc::now\(\);[\s\S]*?validate_schedule_for_update\(&scheduled_at, storage_to_status\(&post\.status\)\?, now\)\?[\s\S]*?update\.exec\(txn\)\.await/,
  "CC-08.04: rustok-blog must validate schedule against locked post state before writing",
);

// ---------------------------------------------------------------------------
// Verification outcome
// ---------------------------------------------------------------------------
if (failures.length > 0) {
  console.error("Database transactions and concurrency guards verification failed:");
  for (const failure of failures) {
    console.error(`- ${failure}`);
  }
  process.exit(1);
}

console.log("Database transactions, concurrency guards, and data integrity verification passed successfully!");
