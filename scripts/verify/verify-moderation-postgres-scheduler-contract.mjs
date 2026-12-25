import fs from "node:fs";

const test = fs.readFileSync(
  "crates/modules/rustok-moderation/tests/postgres_scheduler_contract.rs",
  "utf8",
);
const docs = fs.readFileSync(
  "crates/modules/rustok-moderation/docs/postgres-scheduler-contract.md",
  "utf8",
);
const scheduler = fs.readFileSync(
  "crates/modules/rustok-moderation/src/application_scheduler.rs",
  "utf8",
);
const runtime = fs.readFileSync("crates/libs/rustok-runtime/src/lib.rs", "utf8");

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
  'with_moderation_databases(["rustok_moderation_scheduler"]',
  'database.migrate().await?',
  'ModerationModule.register_runtime_extensions(&mut extensions)',
  'ModuleWorkRegistrations',
  'registrations.register_all(&host, &scheduler).await?',
  'two_schedulers_converge_on_one_domain_call',
  'tokio::join!(first.run_once(), second.run_once())',
  'assert_eq!(adapter.call_count(), 1)',
  'application_attempt_claimed',
  'case_application_started',
  'case_closed',
  'stop_signal_prevents_new_moderation_claim',
  '.run_until_stopped(stop_rx, Duration::from_millis(1))',
  'ModerationApplicationOperationStatus::Pending',
  'expired_claim_is_recovered_by_scheduler_without_duplicate_start_transition',
  'claim_application_operation',
  "lease_expires_at = NOW() - INTERVAL '1 second'",
  'operation.attempt_count, 2',
  'closed.revision, after_first_claim.revision + 1',
]) {
  requireText(test, marker, `Moderation PostgreSQL scheduler contract is missing ${marker}`);
}

for (const marker of [
  'Candidate discovery is intentionally read-only',
  'dispatch_application_operation_once',
]) {
  requireText(scheduler, marker, `Moderation scheduler source invariant is missing ${marker}`);
}
for (const marker of ['pub async fn run_until_stopped', 'A stop prevents future claims']) {
  requireText(runtime, marker, `Shared runtime scheduler invariant is missing ${marker}`);
}

for (const marker of [
  'Multi-host convergence',
  'Graceful stop',
  'Crash / lease recovery',
  'read-only generic discovery does not become an alternative lease authority',
  'cargo test -p rustok-moderation --test postgres_scheduler_contract',
]) {
  requireText(docs, marker, `Moderation PostgreSQL scheduler handoff is missing ${marker}`);
}

console.log("Moderation PostgreSQL scheduler runtime contract source guard passed");
