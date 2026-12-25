import fs from "node:fs";

const test = fs.readFileSync(
  "crates/modules/rustok-moderation/tests/application_operation_migration_contract.rs",
  "utf8",
);
const docs = fs.readFileSync(
  "crates/modules/rustok-moderation/docs/application-operation-migration-contract.md",
  "utf8",
);
const migration = fs.readFileSync(
  "crates/modules/rustok-moderation/src/migrations/m20260807_000004_create_moderation_application_operations.rs",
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
  "sqlite_clean_install_has_application_operation_schema",
  "sqlite_upgrade_backfills_only_typed_decisions",
  "postgres_clean_and_upgrade_application_operation_migration_contract",
  "TestMigrator::up(&db, Some(3)).await?",
  "TestMigrator::up(&upgrade_db, Some(3)).await?",
  "with_moderation_databases(",
  '"rustok_moderation_migration_clean"',
  '"rustok_moderation_migration_upgrade"',
  "postgres_admission_requires_explicit_disposable_url",
  "seed_legacy_decisions",
  "moderation_decision_effects",
  '"schema_version":1',
  '"type":"no_domain_mutation"',
  "assert_application_schema",
  "idx_moderation_application_operations_due",
  "idx_moderation_application_operations_case",
  "tenant_matches",
  "case_matches",
  "hash_matches",
  "module_matches",
  "kind_matches",
  "subject_matches",
  "revision_matches",
  "due_matches",
  "created_matches",
  "updated_matches",
  "lease_empty",
  "error_empty",
  "applied_empty",
  "fixture.untyped_decision_id",
]) {
  requireText(test, marker, `Moderation application migration contract is missing ${marker}`);
}

for (const marker of [
  "JOIN moderation_decision_effects e",
  "WHERE NOT EXISTS",
  "'pending'",
  "d.created_at",
  "subject_revision >= 1",
  "attempt_count >= 0",
]) {
  requireText(migration, marker, `Moderation application migration source invariant is missing ${marker}`);
}

for (const marker of [
  "Clean install",
  "Upgrade fixture",
  "backfill **only** the typed decision",
  "old `effect: None` decisions remain non-dispatchable",
  "SQLite and PostgreSQL",
  "cargo test -p rustok-moderation --test application_operation_migration_contract",
]) {
  requireText(docs, marker, `Moderation application migration handoff is missing ${marker}`);
}

console.log("Moderation application-operation migration contract source guard passed");
