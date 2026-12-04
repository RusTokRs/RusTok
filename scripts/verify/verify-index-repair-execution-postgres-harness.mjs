#!/usr/bin/env node

import { readFile } from 'node:fs/promises';

const files = {
  postgres: 'crates/modules/rustok-index/tests/support/postgres.rs',
  support: 'crates/modules/rustok-index/tests/support/drift_repair.rs',
  environment: 'crates/modules/rustok-index/tests/drift_repair_postgres_environment_test.rs',
  recovery: 'crates/modules/rustok-index/tests/drift_repair_recovery_postgres_test.rs',
  execution: 'crates/modules/rustok-index/tests/drift_repair_concrete_execution_postgres_test.rs',
  contract:
    'crates/modules/rustok-index/contracts/evidence/concrete-repair-postgres-execution-contract.json',
  runner: 'scripts/evidence/capture-index-repair-postgres.mjs',
  retainedVerifier: 'scripts/verify/verify-index-repair-retained-evidence.mjs',
  doc: 'crates/modules/rustok-index/docs/m6-repair-execution-postgres-harness.md',
  admissionDoc: 'crates/modules/rustok-index/docs/m6-repair-retained-evidence-admission.md',
  plan: 'crates/modules/rustok-index/docs/implementation-plan.md',
  aggregate: 'scripts/verify/verify-index-query-contract.mjs',
};

const content = Object.fromEntries(
  await Promise.all(
    Object.entries(files).map(async ([name, path]) => [name, await readFile(path, 'utf8')]),
  ),
);

function requireMarkers(name, markers) {
  for (const marker of markers) {
    if (!content[name].includes(marker)) {
      throw new Error(`${files[name]} missing ${marker}`);
    }
  }
}

requireMarkers('postgres', [
  'const DATABASE_ENV: &str = "RUSTOK_INDEX_TEST_DATABASE_URL";',
  'const FALLBACK_ENV: &str = "DATABASE_URL";',
]);
requireMarkers('support', [
  'let database_url = postgres::database_url()?;',
  'CREATE SCHEMA',
  'CREATE TABLE tenants',
  'rustok_index::IndexModule.migrations()',
  'migration.up(&manager).await?',
  'migration.down(&manager).await?',
  'PostgresSchemaRegistrationStore',
  'PostgresMutationStore',
  'PostgresIndexDriftFindingWriter',
  'PostgresIndexDriftRepairStore',
  'PostgresIndexDriftRepairRecoveryStore',
  'RecoveryAwareIndexDriftRepairStore',
  'RecoveryAwareIndexDriftRepairOwner',
  'PostgresIndexDriftMissingEntityEvidenceReader',
  'PostgresIndexDriftMissingEntityRepairOwner',
  'PostgresIndexDriftOrphanLinkEvidenceReader',
  'PostgresIndexDriftOrphanLinkRepairOwner',
  'index_confirmed_missing_entity_evidence_v1',
  'index_confirmed_orphan_link_evidence_v1',
  'index_confirmed_orphan_link_identity_v1',
  'max_connections(1)',
  'SET search_path TO',
]);

requireMarkers('environment', [
  'repair_evidence_environment_reports_postgres_version',
  "current_setting('server_version') AS server_version",
  "current_setting('server_version_num') AS server_version_num",
  'RUSTOK_INDEX_REPAIR_EVIDENCE postgres_server_version=',
  'RUSTOK_INDEX_REPAIR_EVIDENCE postgres_server_version_num=',
]);

requireMarkers('recovery', [
  'migrations_recovery_guard_and_concurrent_reservation_are_executable',
  'pg_blocking_pids(a.pid)',
  'release_when_both_wait(&monitor, blocker, blocker_pid)',
  'tokio::join!',
  'IndexDriftRepairNotStartedReason::FindingBusy',
  'count_repair_commands(&database, finding_id).await?, 1',
  'count_recovery_decisions(&database, winner_command_id)',
  'index_drift_repair_command_id_conflict',
  'IndexDriftRepairRecoveryAction::Pause',
  'IndexDriftRepairRecoveryOutcome::AlreadyApplied',
  'IndexDriftRepairRecoveryOutcome::StaleRevision',
  'force_complete_repair(&database, winner_command_id)',
  'IndexDriftRepairRecoveryAction::Resume',
  'mutate_completed_command',
  'database.migrate_down().await?',
  'index_consistency_finding_repair_recovery_decisions',
  'index_consistency_finding_repair_commands',
]);

requireMarkers('execution', [
  'missing_and_orphan_crash_windows_resume_exactly',
  'repair_evidence_after_commit_crash',
  'MISSING_DELIVERY_SOURCE',
  'ORPHAN_DELIVERY_SOURCE',
  'IndexDriftRepairOutcome::Repaired',
  'IndexDriftRepairOutcome::AlreadyCompleted',
  'exact_link_count(',
  'recovery_admission_fences_side_effect_and_completion',
  'GateBeforeOwnerEvidence',
  'GateAfterOwnerEvidence',
  'IndexDriftRepairRecoveryAction::Pause',
  'index_drift_repair_recovery_paused',
  'IndexDriftRepairRecoveryAction::Abandon',
  'index_drift_repair_recovery_abandoned',
  'orphan_commitments_and_normal_mutations_fail_closed',
  'source-moved',
  'link-substituted',
  'target-restored',
  'absence-moved',
  'normal-mutation',
  'before_not_repairable',
  'index_drift_repair_source_changed',
  'orphan_fence_survives_commit_and_crash_recovery_preserves_restored_edge',
  'after_not_converged',
]);

for (const name of ['support', 'environment', 'recovery', 'execution']) {
  for (const forbidden of [
    '#[ignore]',
    'async_graphql',
    'Router::new',
    'ModuleRuntimeExtensions',
    'tokio::time::sleep',
    'repair_all',
    'automatic_repair',
  ]) {
    if (content[name].includes(forbidden)) {
      throw new Error(`${files[name]} contains forbidden harness capability ${forbidden}`);
    }
  }
}

requireMarkers('contract', [
  '"packet": "concrete-repair-postgres-execution-contract"',
  '"status": "runtime_execution_contract_locked"',
  '"execution_scope": "opt_in_postgresql_runtime_execution_pending"',
  '"evidence_status": "runtime_execution_pending"',
  '"drift_repair_postgres_environment_test"',
  '"drift_repair_recovery_postgres_test"',
  '"drift_repair_concrete_execution_postgres_test"',
  '"migrations_recovery_guard_and_concurrent_reservation_are_executable"',
  '"missing_and_orphan_crash_windows_resume_exactly"',
  '"recovery_admission_fences_side_effect_and_completion"',
  '"orphan_commitments_and_normal_mutations_fail_closed"',
]);

requireMarkers('runner', [
  'validateDatabaseUrl()',
  'classifyDatabaseUrl(value)',
  'ensureCleanCommit()',
  '["status", "--porcelain=v1", "--untracked-files=all"]',
  'const initialSourceSha256 = sourceHashes();',
  'const finalSourceSha256 = sourceHashes();',
  'requireOneMarker(',
  'requirePassedCase(output, requiredCase.case)',
  'sanitizeOutput(result.stdout, databaseUrl.value)',
  'assertSanitizedLog("retained stdout", stdoutLog)',
  'writePacketAndLogs(packet, stdoutLog, stderrLog)',
  'working_tree_clean_before_run: true',
  'source_unchanged_during_run: true',
  'final_status: "pass"',
]);

requireMarkers('retainedVerifier', [
  'PostgreSQL owner execution remains pending',
  'retained evidence packet and both logs must appear atomically',
  'retained evidence is stale for source file',
  'verifyNoSecrets("retained evidence packet", evidenceText)',
  'all required cases passed',
]);

requireMarkers('doc', [
  'Status: `source_ready_owner_execution_pending`.',
  'executable source, not admitted production evidence',
  '`RUSTOK_INDEX_TEST_DATABASE_URL`',
  'independent one-connection pools',
  '`drift_repair_postgres_environment_test`',
  '**pause before owner admission**',
  '**abandon after side effect but before completion**',
  'source-version movement',
  'exact link substitution',
  'authoritative target restoration',
  'target absence-version movement',
  '`capture-index-repair-postgres.mjs`',
  'Tests, Node verifiers, formatting, Cargo checks',
]);

requireMarkers('admissionDoc', [
  'Status: `source_complete_owner_execution_pending`.',
  'runtime_execution_pending',
  'clean Git commit',
  'complete retained stdout and stderr',
  'does not emit the connection URL',
  'A partial set is rejected by the verifier.',
  'Do not hand edit the runtime packet',
  'were not executed by the implementation agent',
]);

for (const name of ['doc', 'admissionDoc']) {
  for (const forbidden of [
    'Status: `complete`',
    'PostgreSQL execution passed',
    'all scenarios passed',
    'CI passed',
  ]) {
    if (content[name].includes(forbidden)) {
      throw new Error(`${files[name]} overclaims unexecuted evidence with ${forbidden}`);
    }
  }
}

requireMarkers('plan', [
  'M6 - execute and admit concrete repair evidence',
  'source_ready_owner_execution_pending',
  'drift_repair_recovery_postgres_test',
  'drift_repair_concrete_execution_postgres_test',
]);
requireMarkers('aggregate', [
  "'verify-index-repair-execution-postgres-harness.mjs'",
  "'verify-index-repair-retained-evidence.mjs'",
]);

console.log('Index concrete repair PostgreSQL harness and admission contract verified');
