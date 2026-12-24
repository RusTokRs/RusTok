import fs from "node:fs";
import { containsMarker } from "./lib/forum-source-verification.mjs";

const test = fs.readFileSync(
  "crates/modules/rustok-distribution/tests/forum_moderation_lost_response_postgres.rs",
  "utf8",
);
const docs = fs.readFileSync(
  "crates/modules/rustok-moderation/docs/forum-lost-response-postgres-contract.md",
  "utf8",
);
const distributionCargo = fs.readFileSync(
  "crates/modules/rustok-distribution/Cargo.toml",
  "utf8",
);

function requireText(source, needle, message) {
  if (!containsMarker(source, needle)) throw new Error(message);
}

for (const marker of [
  '#![cfg(all(feature = "mod-forum", feature = "mod-moderation"))]',
  'OutboxModule.migrations()',
  'TaxonomyModule.migrations()',
  'ForumModule.migrations()',
  'rustok_moderation::ModerationModule.migrations()',
  'CategoryService::new',
  'TopicService::new',
  'in_process_forum_taxonomy_port(db.clone())',
  'ReplyService::new',
  'assert_eq!(count_status_events(&database.db).await?, 0)',
  'assert!(transport.supports_transactional_writes())',
  'OutboxTransport::new(db)',
  'ForumModerationSubjectAdapterFactory::reply()',
  /factory\.build\(\s*&HostRuntimeContext::new\(database\.db\.clone\(\)\)\s*\.with_shared_value\(event_bus\(database\.db\.clone\(\)\)\)\s*,?\s*\)/,
  'with_postgres_databases_from_template0(&admin_url, [&name]',
  'unique_postgres_database_name("rustok_forum_moderation_lost_response")',
  'owner.connect_single_session().await?',
  'self.owner.connect_single_session().await?',
  '#[ignore = "requires an explicitly disposable PostgreSQL admin URL"]',
  'postgres_admission_requires_explicit_disposable_url',
  'CREATE TABLE tenants',
  'INSERT INTO users',
  'ModerationDecisionKind::Hide',
  'ModerationVisibilityState::Hidden',
  'application_context(seed.tenant_id, decision.id, "lost-response-first")',
  'ModerationApplicationOperationStatus::Pending',
  'ModerationCaseStatus::Decided',
  'dispatch_application_operation_once',
  'ModerationApplicationOperationStatus::Applied',
  'ModerationCaseStatus::Closed',
  'forum_reply_moderation_subject_revisions',
  "event_type = 'forum.reply.status_changed'",
  'owner_operation_receipts',
  "owner_slug = 'forum'",
  'APPLY_OPERATION',
  /assert_eq!\(\s*reply_revision\(&database\.db, &seed\)\.await\?,\s*revision_after_first\s*,?\s*\)/,
]) {
  requireText(test, marker, `Forum/Moderation lost-response PostgreSQL contract is missing ${marker}`);
}

for (const forbidden of ['CREATE SCHEMA', 'DROP SCHEMA', 'env::var("DATABASE_URL")', 'INSERT INTO forum_categories', 'INSERT INTO forum_topics']) {
  if (containsMarker(test, forbidden)) {
    throw new Error(`Forum/Moderation contract bypasses database ownership: ${forbidden}`);
  }
}

for (const marker of [
  'mod-moderation = ["dep:rustok-moderation"]',
  'mod-forum = ["dep:rustok-forum"',
]) {
  requireText(
    distributionCargo,
    marker,
    `Distribution feature graph no longer supports the cross-owner evidence boundary: ${marker}`,
  );
}

for (const marker of [
  'response-loss window',
  'before** the adapter reaches its subject-revision fence',
  'exactly one completed Forum owner-operation receipt',
  'producer mutation was not executed twice',
  '--features mod-forum,mod-moderation',
]) {
  requireText(docs, marker, `Forum/Moderation lost-response handoff is missing ${marker}`);
}

console.log("Forum/Moderation lost-response PostgreSQL source guard passed");
