#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";
import { pinnedActionProblem } from "./lib/workflow-pins.mjs";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "../..");
const failures = [];

function read(relativePath) {
  return fs.readFileSync(path.join(repoRoot, relativePath), "utf8");
}

function requireFile(relativePath) {
  if (!fs.existsSync(path.join(repoRoot, relativePath))) {
    failures.push(`${relativePath}: required file is missing`);
    return false;
  }
  return true;
}

function forbidFile(relativePath) {
  if (fs.existsSync(path.join(repoRoot, relativePath))) {
    failures.push(`${relativePath}: temporary file must not exist`);
  }
}

function requireMarkers(relativePath, markers) {
  if (!requireFile(relativePath)) return;
  const source = read(relativePath);
  for (const marker of markers) {
    const present = marker instanceof RegExp ? marker.test(source) : source.includes(marker);
    if (!present) failures.push(`${relativePath}: missing marker ${marker}`);
  }
}

function requireOccurrenceCount(relativePath, marker, expected) {
  if (!requireFile(relativePath)) return;
  const source = read(relativePath);
  const actual = source.split(marker).length - 1;
  if (actual !== expected) {
    failures.push(`${relativePath}: expected ${expected} occurrence(s) of ${marker}, found ${actual}`);
  }
}

function forbidMarkers(relativePath, markers) {
  if (!requireFile(relativePath)) return;
  const source = read(relativePath);
  for (const marker of markers) {
    if (source.includes(marker)) failures.push(`${relativePath}: forbidden marker ${marker}`);
  }
}

const smokeTest = "crates/utils/rustok-migrations/tests/postgres_zero_migration_smoke.rs";
requireMarkers(smokeTest, [
  "mod support;",
  "load_backfill_fixtures()",
  'env_binary_flag("RUSTOK_MIGRATION_SMOKE_REUSE_DB")',
  'env_binary_flag("RUSTOK_MIGRATION_SMOKE_ROLLBACK_LATEST")',
  "backfill fixtures require RUSTOK_MIGRATION_SMOKE_REUSE_DB=1",
  "if reuse_database {",
  "reused migration smoke database",
  "must already exist and be reachable",
  "fresh migration smoke database {database_name} must be created",
  "create_database(&admin, &database_name)",
  "finish_fixture(&admin, &database_name, smoke_result).await",
  "drop_database_if_exists(admin, name).await",
  "RUSTOK_MIGRATION_SMOKE_ADMIN_URL must name an isolated PostgreSQL instance",
  "apply_migrations_and_assert_schema(",
  "&backfill_fixtures,",
  "apply_backfill_setup(initial.database(), backfill_fixtures).await?;",
  "StepRunner::connect(target_url, Migrator::migrations()).await?",
  "current.apply_next().await?",
  "assert_backfill_results(current.database(), backfill_fixtures).await?;",
  "assert_backfill_results(current.database(), std::slice::from_ref(fixture)).await?;",
  "rollback_latest_and_reapply(current.database())",
  "Migrator::down(db, Some(1))",
  "Migrator::get_applied_migrations_read_only(db).await?",
  "if names != [rolled_back_name]",
  "one-step rollback must expose exactly one pending migration",
  "rolled-back migration {rolled_back_name} must reapply successfully",
  'assert_no_pending_migrations(db, "rollback reapply")',
  "assert_schema_contract(current.database()).await?;",
  "Migrator::get_pending_migrations(db)",
  'assert_trigger_exists(db, "trg_products_normalize_channel_visibility")',
  'assert_trigger_exists(db, "trg_products_enforce_channel_visibility")',
  'assert_trigger_does_not_exist(db, "trg_products_normalize_channel_visibility")',
  'parse_binary_flag("RUSTOK_MIGRATION_SMOKE_ROLLBACK_LATEST", Some("1"))',
]);
forbidMarkers(smokeTest, [
  "drop_database_if_exists(&admin, &database_name)",
  "postgres://postgres:postgres@localhost:5432/postgres",
]);

requireMarkers("crates/utils/rustok-migrations/tests/support/mod.rs", ["pub mod backfill_fixtures;"]);
requireMarkers("crates/utils/rustok-migrations/tests/support/backfill_fixtures.rs", [
  "pub struct BackfillFixture",
  'std::env::var("RUSTOK_MIGRATION_SMOKE_BACKFILL_FIXTURES")',
  "pub async fn apply_setup",
  "execute_unprepared(&fixture.setup_sql)",
  "pub async fn assert_results",
  "query_all_raw(Statement::from_string(",
  "assertion must return exactly one row",
  'rows[0].try_get("", "passed")',
  "assertion must return boolean column `passed`",
  "schema_version must be 1",
  "fixtures must be an array",
  "fixtures[{index}].id duplicates",
  "fixture_document_requires_assertion_sql",
  "fixture_document_accepts_multiple_cases_with_unique_ids",
]);

const smokeScript = "scripts/verify/verify-migration-smoke.sh";
requireMarkers(smokeScript, [
  'RUSTOK_MIGRATION_SMOKE_ADMIN_URL:?Set RUSTOK_MIGRATION_SMOKE_ADMIN_URL',
  "RUSTOK_MIGRATION_SMOKE_REUSE_DB",
  "RUSTOK_MIGRATION_SMOKE_ROLLBACK_LATEST",
  'mode="reuse-upgrade-stepwise"',
  'mode="reuse-upgrade-stepwise-restart"',
  'mode="${mode}+rollback-latest"',
  "cargo test --locked -p rustok-migrations",
  "postgres_zero_migration_smoke_applies_from_empty_database",
]);
forbidMarkers(smokeScript, ["-p migration ", "|| true", "postgres://postgres:postgres@localhost:5432/postgres"]);

requireMarkers("crates/utils/rustok-migrations/src/bin/export_migration_plan.rs", [
  "let (output, schema) = parse_arguments()?;",
  "let mut schema = InstallationSchema::Standard;",
  "schema = InstallationSchema::Iggy;",
  "schema.inventory()?",
  "serde_json::to_string_pretty(&plan)?",
  '"--output"',
]);
requireMarkers("crates/utils/rustok-migrations/src/lib.rs", [
  /MigrationInventory::compose\(\s*platform_migrations\(self\),\s*&module_migration_sources\(self\),?\s*\)/,
  "&rustok_iggy_connector::IggyConnectorModule",
]);
requireMarkers("crates/utils/rustok-migrations/src/inventory.rs", [
  "composed migration plan must not be empty",
  "schema_version: 1",
  "source.migration_dependencies()",
  "source.migration_safety_metadata()",
  "use_transaction: migration.use_transaction()",
  "pub fn new<M: RusToKModule>",
  "source: &'a dyn rustok_core::MigrationSource",
]);
requireMarkers("scripts/verify/verify-migration-plan-compatibility.mjs", [
  "function readPlan",
  "function comparePlans",
  "head migration plan has",
  "migration ${index + 1} changed from",
  "migration history is append-only",
  "function runSelfTest",
]);
requireMarkers("scripts/verify/verify-migration-plan-self-test.mjs", [
  "verify-migration-plan-compatibility.mjs",
  '"--self-test"',
]);

requireMarkers("docs/migrations/backfill-contracts.json", [
  '"schema_version": 1',
  '"contracts":',
]);
requireMarkers("scripts/verify/verify-migration-backfill-contracts.mjs", [
  "function appendedMigrations",
  "function validateContracts",
  "appended migration ${migration} has no backfill contract",
  'contract.mode === "fixture"',
  "setup_sql",
  "assertion_sql",
  "backfill fixture(s) selected",
  "function runSelfTest",
]);
requireMarkers("scripts/verify/verify-migration-backfill-self-test.mjs", [
  "verify-migration-backfill-contracts.mjs",
  '"--self-test"',
]);

requireMarkers("scripts/verify/verify-migration-infrastructure-approval.mjs", [
  'const APPROVAL_LABEL = "migration-infra-approved"',
  "const PROTECTED_PATHS",
  ".github/workflows/migration-compatibility.yml",
  ".github/workflows/migration-infrastructure-approval.yml",
  "export_migration_plan.rs",
  "crates/utils/rustok-migrations/src/inventory.rs",
  "crates/utils/rustok-migrations/src/inventory/tests.rs",
  "postgres_zero_migration_smoke.rs",
  "tests/support/mod.rs",
  "tests/support/backfill_fixtures.rs",
  "verify-migration-plan-compatibility.mjs",
  "verify-migration-plan-self-test.mjs",
  "verify-migration-backfill-contracts.mjs",
  "verify-migration-backfill-self-test.mjs",
  "verify-migration-compatibility-contract.mjs",
  "verify-migration-infra-self-test.mjs",
  'import os from "node:os"',
  "fs.lstatSync(file, { throwIfNoEntry: false })",
  "stats.isSymbolicLink()",
  "stats.isFile()",
  "function isUnsafeFileState",
  "function unsafeProtectedPaths",
  "protected migration infrastructure must be regular files",
  "function changedProtectedPaths",
  "function approvalDecision",
  'fs.symlinkSync("missing.txt", path.join(fixtureRoot, "dangling.txt"))',
  'fileState(fixtureRoot, "dangling.txt")',
  "function runSelfTest",
]);
requireMarkers("scripts/verify/verify-migration-infra-self-test.mjs", [
  "verify-migration-infrastructure-approval.mjs",
  '"--self-test"',
]);

const workflow = ".github/workflows/migration-compatibility.yml";
requireMarkers(workflow, [
  "name: Migration Compatibility",
  "pull_request:",
  "types:",
  "opened",
  "synchronize",
  "reopened",
  "labeled",
  "unlabeled",
  "allow_infrastructure_changes:",
  "permissions:\n  contents: read",
  "persist-credentials: false",
  "Migration harness preflight",
  "Checkout base policy source",
  "Checkout head policy as untrusted data",
  "Verify base approval policy fixtures",
  "Require approval for migration harness changes",
  "PR_LABELS_JSON:",
  "EXPLICIT_APPROVAL:",
  "base/scripts/verify/verify-migration-infrastructure-approval.mjs",
  "needs: infrastructure-preflight",
  "Append-only migration plan",
  "timeout-minutes: 25",
  "Export base migration plan",
  "Export head migration plan",
  "--bin export-migration-plan",
  "migration-plans/base.json",
  "migration-plans/head.json",
  "Compare migration plans with base policy",
  "base/scripts/verify/verify-migration-plan-compatibility.mjs",
  "Select appended migration backfill fixtures",
  "base/scripts/verify/verify-migration-backfill-contracts.mjs",
  "head/docs/migrations/backfill-contracts.json",
  "migration-plans/backfill-fixtures.json",
  "Verify selected backfill fixture artifact",
  "migration-plans-${{ github.run_id }}",
  "needs: migration-plan",
  "image: postgres:16",
  "timeout-minutes: 35",
  "timeout-minutes: 45",
  "Fresh PostgreSQL (${{ matrix.name }})",
  "PostgreSQL N-1 to head upgrade",
  "name: apply-all",
  "name: incremental",
  "name: rollback-latest",
  'rollback_latest: "1"',
  "RUSTOK_MIGRATION_SMOKE_ROLLBACK_LATEST: ${{ matrix.rollback_latest }}",
  'RUSTOK_MIGRATION_SMOKE_ROLLBACK_LATEST: "0"',
  "Checkout base migration source",
  "Checkout head migration source",
  "Create bounded migration test role",
  "postgres://rustok_migration:rustok_migration@localhost:5432/postgres",
  "CREATEDB NOSUPERUSER NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 8",
  "Download selected backfill fixtures",
  "Verify selected backfill fixtures",
  "migration-backfill/backfill-fixtures.json",
  "Apply base migrations and preserve database",
  "Upgrade preserved database with head migrations",
  'RUSTOK_MIGRATION_SMOKE_KEEP_DB: "1"',
  'RUSTOK_MIGRATION_SMOKE_REUSE_DB: "1"',
  'RUSTOK_MIGRATION_SMOKE_INCREMENTAL: "1"',
  "RUSTOK_MIGRATION_SMOKE_BACKFILL_FIXTURES:",
  'manifest-path "$GITHUB_WORKSPACE/base/Cargo.toml"',
  'manifest-path "$GITHUB_WORKSPACE/head/Cargo.toml"',
  "-p rustok-migrations",
  "--locked",
  "target/migration-base",
  "target/migration-head",
]);
// The artifact handoff must use pinned actions. The exact commits are governed by
// verify:workflow-action-pins; repeating one commit here went stale on every bump.
for (const action of ["actions/upload-artifact", "actions/download-artifact"]) {
  const problem = pinnedActionProblem(read(workflow), action);
  if (problem) failures.push(`${workflow}: ${problem}`);
}
requireOccurrenceCount(workflow, "Create bounded migration test role", 2);
requireOccurrenceCount(workflow, "--bin export-migration-plan", 2);
forbidMarkers(workflow, ["--bin export_migration_plan"]);
const migrationManifest = "crates/utils/rustok-migrations/Cargo.toml";
const exporterBlocks = read(migrationManifest)
  .split(/^\s*\[\[bin\]\]\s*$/m)
  .slice(1)
  .map((block) => block.split(/^\s*\[/m)[0])
  .filter((block) => /^\s*name\s*=\s*"export-migration-plan"\s*$/m.test(block));
if (
  exporterBlocks.length !== 1 ||
  !/^\s*path\s*=\s*"src\/bin\/export_migration_plan\.rs"\s*$/m.test(exporterBlocks[0])
) {
  failures.push(`${migrationManifest}: export-migration-plan must declare src/bin/export_migration_plan.rs`);
}
requireOccurrenceCount(
  workflow,
  "CREATEDB NOSUPERUSER NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 8",
  2,
);
forbidMarkers(workflow, [
  "pull_request_target:",
  "Migration harness approval",
  "needs: infrastructure-approval",
  "continue-on-error: true",
  "|| true",
  "RUSTOK_MIGRATION_SMOKE_ADMIN_URL: postgres://postgres:postgres@",
  'head/scripts/verify/verify-migration-plan-compatibility.mjs',
  'head/scripts/verify/verify-migration-backfill-contracts.mjs',
  'bash "$GITHUB_WORKSPACE/base/scripts/verify/verify-migration-smoke.sh"',
]);

const approvalWorkflow = ".github/workflows/migration-infrastructure-approval.yml";
requireMarkers(approvalWorkflow, [
  "name: Migration Infrastructure Approval",
  "pull_request_target:",
  "types:",
  "opened",
  "synchronize",
  "reopened",
  "labeled",
  "unlabeled",
  "allow_infrastructure_changes:",
  "permissions:\n  contents: read",
  "Migration harness approval",
  "Checkout base policy source",
  "Checkout head policy as untrusted data",
  "persist-credentials: false",
  "allow-unsafe-pr-checkout: true",
  "Verify base approval policy fixtures",
  "Require approval for migration harness changes",
  "PR_LABELS_JSON:",
  "EXPLICIT_APPROVAL:",
  "base/scripts/verify/verify-migration-infrastructure-approval.mjs",
  '--labels-json "$PR_LABELS_JSON"',
  '--explicitly-approved "$EXPLICIT_APPROVAL"',
  '--base-dir "$GITHUB_WORKSPACE/base"',
  '--head-dir "$GITHUB_WORKSPACE/head"',
]);
forbidMarkers(approvalWorkflow, [
  "cargo ",
  "npm ",
  "pnpm ",
  "yarn ",
  'node "$GITHUB_WORKSPACE/head/',
  'bash "$GITHUB_WORKSPACE/head/',
  'uses: ./head',
  "contents: write",
  "pull-requests: write",
  "secrets:",
]);

forbidFile(".github/workflows/one-off-wire-migration-backfill-workflow.yml");
forbidFile(".github/workflows/one-off-wire-migration-backfill-master.yml");
forbidFile(".github/workflows/one-off-wire-migration-backfill-fixtures.yml");

requireMarkers(".github/workflows/hardening-gates.yml", [
  "Verify migration plan comparator fixtures",
  "verify-migration-plan-self-test.mjs",
  "Verify migration backfill contract fixtures",
  "verify-migration-backfill-self-test.mjs",
  "Verify migration infrastructure approval fixtures",
  "verify-migration-infra-self-test.mjs",
  "Verify migration compatibility gate structure",
  "verify-migration-compatibility-contract.mjs",
]);
requireMarkers("scripts/verify/verify-all.sh", [
  "verify-migration-plan-self-test.mjs:Migration Plan Comparator Fixtures",
  "verify-migration-backfill-self-test.mjs:Migration Backfill Contract Fixtures",
  "verify-migration-infra-self-test.mjs:Migration Infrastructure Approval Fixtures",
  "verify-migration-compatibility-contract.mjs:Migration Compatibility Gate Structure",
]);

if (failures.length > 0) {
  console.error("Migration compatibility contract verification failed:");
  failures.forEach((failure) => console.error(`✗ ${failure}`));
  process.exit(Math.min(failures.length, 255));
}

console.log(
  "✔ append-only planning, declared backfills, strict fixture assertions, base-owned data-only approval, symlink- and dangling-symlink-safe policy comparison, sandboxed pull-request preflight and execution, bounded PostgreSQL roles, fresh/incremental/rollback, and N-1 upgrade paths are structurally bound",
);
