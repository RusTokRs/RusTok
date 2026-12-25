import fs from "node:fs";

const test = fs.readFileSync(
  "crates/modules/rustok-moderation/tests/postgres_recovery_contract.rs",
  "utf8",
);
const docs = fs.readFileSync(
  "crates/modules/rustok-moderation/docs/postgres-recovery-contract.md",
  "utf8",
);

const fixture = fs.readFileSync(
  "crates/modules/rustok-moderation/tests/support/mod.rs",
  "utf8",
);

function requireText(source, needle, message) {
  if (!source.includes(needle)) throw new Error(message);
}

for (const marker of [
  'const DATABASE_ENV: &str = "RUSTOK_MODERATION_TEST_DATABASE_URL"',
  'validate_admin_url(env::var(DATABASE_ENV).ok())?',
  'with_postgres_databases_from_template0(&admin_url, requested',
  'self.0.connect_single_session().await?',
  'TestMigrator::up(&migration, None).await?',
]) {
  requireText(fixture, marker, `Moderation shared database ownership missing ${marker}`);
}
for (const marker of ['DROP SCHEMA', 'CREATE SCHEMA', 'env::var("DATABASE_URL")']) {
  if (test.includes(marker) || fixture.includes(marker)) {
    throw new Error(`Moderation fixture must not use manual schema lifecycle or implicit admission: ${marker}`);
  }
}
requireText(test, '#[ignore = "requires explicit disposable RUSTOK_MODERATION_TEST_DATABASE_URL',
  "Moderation PostgreSQL contract must be explicitly selected");


for (const marker of [
  'with_moderation_databases(["rustok_moderation_recovery"]',
  'database.migrate().await?',
  'claim_application_operation',
  'mark_application_rejected',
  'operator_requeue_application_replay_safe',
  'ModerationError::IdempotencyConflict',
  'attempt_count, 2',
  'mark_application_applied',
  'applied decisions must never be requeued',
  'operator_reconcile_legacy_application_replay_safe',
  "SET status = 'rejected'",
  "SET status = 'applied'",
  'applied_revision = subject_revision',
  'ModerationCaseStatus::Escalated',
  'ModerationCaseStatus::Closed',
  'active_deduplication_key IS NULL',
]) {
  requireText(test, marker, `Moderation PostgreSQL recovery contract is missing ${marker}`);
}

for (const marker of [
  'receipt replays identical operator input',
  '`applied` remains terminal',
  'legacy rejected/applied rows',
  'cargo test -p rustok-moderation --test postgres_recovery_contract',
]) {
  requireText(docs, marker, `Moderation PostgreSQL recovery handoff is missing ${marker}`);
}

console.log("Moderation PostgreSQL recovery contract source guard passed");
