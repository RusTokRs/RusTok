import fs from "node:fs";

const test = fs.readFileSync(
  "crates/modules/rustok-moderation/tests/postgres_dispatch_contract.rs",
  "utf8",
);
const docs = fs.readFileSync(
  "crates/modules/rustok-moderation/docs/postgres-dispatch-contract.md",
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
  'with_moderation_databases(["rustok_moderation_dispatch"]',
  'database.migrate().await?',
  'impl ModerationSubjectCommandPort for RecordingAdapter',
  'concurrent_dispatch_calls_exact_adapter_once',
  'tokio::join!',
  'ModerationSubjectKind::ForumPost',
  'ModerationSubjectKind::ForumTopic',
  'assert!(wrong.calls().is_empty())',
  'APPLICATION_ADAPTER_DEADLINE_SECONDS',
  'missing_exact_adapter_never_falls_back',
  'moderation.application_adapter_missing',
  'retryable_attempt_reuses_decision_idempotency_on_next_attempt',
  'assert_ne!(calls[0].correlation_id, calls[1].correlation_id)',
  'assert_eq!(calls[0].command, calls[1].command)',
  'adapter_errors_and_invalid_success_are_classified_fail_closed',
  'PortError::conflict',
  'PortError::validation',
  'AdapterBehavior::InvalidEvidence',
  'moderation.application_evidence_invalid',
  'make_operation_due',
]) {
  requireText(test, marker, `Moderation PostgreSQL dispatcher contract is missing ${marker}`);
}

for (const marker of [
  'multi-host CAS + exact adapter routing',
  'missing exact adapter is retryable',
  'retry identity across attempts',
  'fail-closed outcome classification',
  'not** a replacement for a domain receipt implementation',
  'cargo test -p rustok-moderation --test postgres_dispatch_contract',
]) {
  requireText(docs, marker, `Moderation PostgreSQL dispatcher handoff is missing ${marker}`);
}

console.log("Moderation PostgreSQL dispatcher contract source guard passed");
