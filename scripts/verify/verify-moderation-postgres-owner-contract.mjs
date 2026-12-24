import fs from "node:fs";

const test = fs.readFileSync(
  "crates/modules/rustok-moderation/tests/postgres_owner_contract.rs",
  "utf8",
);
const docs = fs.readFileSync(
  "crates/modules/rustok-moderation/docs/postgres-owner-contract.md",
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
  'with_moderation_databases(["rustok_moderation_contract"]',
  'database.migrate().await?',
  'concurrent_active_case_admission_converges',
  'decision_effect_and_pending_application_commit_together',
  'concurrent_assignment_uses_revision_cas',
  'tokio::join!',
  'active_deduplication_key IS NOT NULL',
  'moderation_case_reports',
  "status = 'attached'",
  'moderation_decision_effects',
  'moderation_application_operations',
  'decision_hash',
  'subject_revision',
  '"pending"',
  'attempt_count',
  'ModerationError::RevisionConflict',
]) {
  requireText(test, marker, `Moderation PostgreSQL owner contract is missing ${marker}`);
}

for (const marker of [
  'active-case convergence',
  'typed decision/effect/application atomicity',
  'revision CAS contention',
  'cargo test -p rustok-moderation --test postgres_owner_contract',
]) {
  requireText(docs, marker, `Moderation PostgreSQL handoff is missing ${marker}`);
}

console.log("Moderation PostgreSQL owner contract source guard passed");
