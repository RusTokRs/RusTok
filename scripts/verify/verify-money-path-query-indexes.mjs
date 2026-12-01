#!/usr/bin/env node
// Fast source-level guardrails for the query/index alignment of the money-path
// queues the relay and the admin surfaces read every iteration.

import { readFileSync } from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

function readRepo(relativePath) {
  try {
    return readFileSync(path.join(repoRoot, relativePath), "utf8");
  } catch {
    failures.push(`${relativePath}: source file is missing`);
    return "";
  }
}

function requireText(text, pattern, description) {
  const found = typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (!found) failures.push(description);
}

// --- outbox relay claim read ------------------------------------------------
// The claim predicate is (status = pending) AND liveness conditions on
// claimed_at / next_attempt_at, ordered by created_at, so the covering index
// leads with the status filter and carries the ordered column. A predicate or
// order change without the index (or the reverse) silently turns the relay into
// a full-table sort per iteration.
const outboxRelay = readRepo("crates/modules/rustok-outbox/src/relay.rs");
requireText(
  outboxRelay,
  "entity::Column::Status.eq(SysEventStatus::Pending)",
  "relay claim must filter the pending status",
);
requireText(
  outboxRelay,
  "entity::Column::ClaimedAt.is_null()",
  "relay claim must read never-claimed rows",
);
requireText(
  outboxRelay,
  "Self::claim_reclaimable_at(backend, stale_before)",
  "relay claim must apply the bounded reclaimability predicate",
);
requireText(
  outboxRelay,
  "entity::Column::ClaimedAt.lte(cutoff)",
  "reclaimability must admit only expired claims",
);
requireText(
  outboxRelay,
  "Self::claim_live_after(backend, live_cutoff)",
  "relay capacity must count only live claims",
);
requireText(
  outboxRelay,
  "entity::Column::ClaimedAt.gt(cutoff)",
  "live-claim predicate must exclude expired claims",
);
requireText(
  outboxRelay,
  "Self::retry_due_at(backend, eligible_at)",
  "relay claim and update must respect the fixed pass horizon",
);
requireText(
  outboxRelay,
  "entity::Column::NextAttemptAt.lte(eligible_at)",
  "retry schedule must be bounded by the relay pass horizon",
);
requireText(
  outboxRelay,
  "order_by_asc(entity::Column::CreatedAt)",
  "relay claim must keep created-at order",
);

const outboxMigration = readRepo("crates/libs/rustok-outbox-storage/src/migration.rs");
requireText(
  outboxMigration,
  'name("idx_sys_events_pending_created_at")',
  "outbox claim index name",
);
const claimIndex = outboxMigration.slice(
  outboxMigration.indexOf("pub async fn create_sys_events_claim_index"),
  outboxMigration.indexOf("pub async fn drop_sys_events_claim_index"),
);
for (const column of [".col(SysEvents::Status)", ".col(SysEvents::CreatedAt)"]) {
  requireText(claimIndex, column, `outbox claim index column ${column}`);
}
requireText(
  outboxMigration,
  "create_sys_events_claim_index(manager).await?;",
  "module-owned sys_events migration must create the claim index",
);
requireText(
  outboxMigration,
  "pub async fn drop_sys_events_claim_index(",
  "outbox claim index drop helper",
);

const platformMigration = readRepo(
  "crates/utils/rustok-migrations/src/m20261007_000014_add_sys_events_claim_index.rs",
);
requireText(
  platformMigration,
  "rustok_outbox::migration::create_sys_events_claim_index(manager).await",
  "platform migration must create the outbox claim index through the owner helper",
);
requireText(
  platformMigration,
  "rustok_outbox::migration::drop_sys_events_claim_index(manager).await",
  "platform migration must drop the outbox claim index through the owner helper",
);
const platformMigrator = readRepo("crates/utils/rustok-migrations/src/lib.rs");
requireText(
  platformMigrator,
  "mod m20261007_000014_add_sys_events_claim_index;",
  "platform claim index migration module",
);
requireText(
  platformMigrator,
  "m20261007_000014_add_sys_events_claim_index::Migration,",
  "platform claim index migration registration",
);

// --- outbox delivered-event retention prune ---------------------------------
// The default prune selects delivered rows older than the window in dispatched-at
// order. An explicit failed-retention policy may separately prune aged DLQ rows;
// pending rows and failed rows without that opt-in remain outside the default path.
const outboxRetention = readRepo("crates/modules/rustok-outbox/src/retention.rs");
const defaultPrune = outboxRetention.slice(
  outboxRetention.indexOf("pub async fn prune_once"),
  outboxRetention.indexOf("async fn verify_event_retention_policy"),
);
requireText(
  defaultPrune,
  "SysEventStatus::Dispatched",
  "default retention prune must select delivered rows",
);
requireText(
  defaultPrune,
  "entity::Column::DispatchedAt",
  "default retention prune must age delivered rows by dispatch time",
);
if (
  defaultPrune.includes("SysEventStatus::Pending") ||
  defaultPrune.includes("SysEventStatus::Failed")
) {
  failures.push("default retention prune must not select pending or failed rows");
}

const pruneEvents = outboxRetention.slice(
  outboxRetention.indexOf("async fn prune_events"),
  outboxRetention.indexOf("async fn prune_secondary"),
);
requireText(
  pruneEvents,
  "entity::Column::Status.eq(status.clone())",
  "retention prune must apply the caller's explicit status",
);
requireText(
  pruneEvents,
  "age_column.is_not_null()",
  "retention prune must skip rows without a delivery/age timestamp",
);
requireText(
  pruneEvents,
  "retention_age_predicate(backend, age_column, cutoff)?",
  "retention prune must bound the retention window",
);
requireText(
  pruneEvents,
  "order_by_asc(age_column)",
  "retention prune must read oldest eligible rows first",
);
requireText(
  pruneEvents,
  "order_by_asc(Expr::cust(retention_age_epoch(age_column)?))",
  "SQLite retention order must use parsed instants",
);
requireText(
  pruneEvents,
  "limit(self.config.batch_size)",
  "retention prune must stay bounded per run",
);
const retentionAge = outboxRetention.slice(
  outboxRetention.indexOf("fn retention_age_epoch"),
  outboxRetention.indexOf("fn no_open_dispatch_attempt_predicate"),
);
requireText(
  retentionAge,
  "entity::Column::DispatchedAt",
  "retention age helper must support dispatch timestamps",
);
requireText(
  retentionAge,
  "column.lte(cutoff)",
  "PostgreSQL retention age must use the indexed native comparison",
);
requireText(
  retentionAge,
  "retention_age_epoch(column)?",
  "SQLite retention age must compare parsed timestamp instants",
);
const pruneSecondary = outboxRetention.slice(
  outboxRetention.indexOf("async fn prune_secondary"),
  outboxRetention.indexOf("fn retention_age_epoch"),
);
requireText(
  pruneSecondary,
  "if let Some(failed_retention) = self.config.failed_retention",
  "failed-event pruning must require explicit retention opt-in",
);
requireText(
  pruneSecondary,
  "SysEventStatus::Failed",
  "explicit failed-event retention must select only the DLQ status",
);
requireText(
  outboxMigration,
  'name("idx_sys_events_dispatched_at")',
  "outbox retention index name",
);
const retentionIndex = outboxMigration.slice(
  outboxMigration.indexOf("pub async fn create_sys_events_retention_index"),
  outboxMigration.indexOf("pub async fn drop_sys_events_retention_index"),
);
for (const column of [".col(SysEvents::Status)", ".col(SysEvents::DispatchedAt)"]) {
  requireText(retentionIndex, column, `outbox retention index column ${column}`);
}
requireText(
  outboxMigration,
  "create_sys_events_retention_index(manager).await?;",
  "module-owned sys_events migration must create the retention index",
);
requireText(
  outboxMigration,
  "pub async fn drop_sys_events_retention_index(",
  "outbox retention index drop helper",
);

const platformRetentionMigration = readRepo(
  "crates/utils/rustok-migrations/src/m20261007_000015_add_sys_events_retention_index.rs",
);
requireText(
  platformRetentionMigration,
  "rustok_outbox::migration::create_sys_events_retention_index(manager).await",
  "platform migration must create the outbox retention index through the owner helper",
);
requireText(
  platformRetentionMigration,
  "rustok_outbox::migration::drop_sys_events_retention_index(manager).await",
  "platform migration must drop the outbox retention index through the owner helper",
);
requireText(
  platformMigrator,
  "mod m20261007_000015_add_sys_events_retention_index;",
  "platform retention index migration module",
);
requireText(
  platformMigrator,
  "m20261007_000015_add_sys_events_retention_index::Migration,",
  "platform retention index migration registration",
);

// --- sys_events has one schema owner ----------------------------------------
// The table shape lives once, in the owner helper. The platform wrapper orders
// it on the platform timeline and delegates; a second copy of the DDL here is
// what made the previous pair drift. The claim and retention indexes arrive
// through their own append-only migrations, and the pair superseded by the claim
// index is dropped by its own migration instead of being re-created.
const platformSchemaWrapper = readRepo(
  "crates/utils/rustok-migrations/src/m20260211_000002_create_sys_events.rs",
);
requireText(
  platformSchemaWrapper,
  "rustok_outbox::migration::create_sys_events_schema(manager).await",
  "platform sys_events migration must delegate to the owner schema helper",
);
requireText(
  platformSchemaWrapper,
  "rustok_outbox::migration::drop_sys_events_schema(manager).await",
  "platform sys_events rollback must delegate to the owner schema helper",
);
for (const duplicatedDdl of ["Table::create()", "Index::create()", "ColumnDef::new("]) {
  if (platformSchemaWrapper.includes(duplicatedDdl)) {
    failures.push(`platform sys_events migration must not duplicate DDL (${duplicatedDdl})`);
  }
}
const schemaHelper = outboxMigration.slice(
  outboxMigration.indexOf("pub async fn create_sys_events_schema"),
  outboxMigration.indexOf("pub async fn drop_sys_events_schema"),
);
if (schemaHelper.includes("Index::create()")) {
  failures.push("the sys_events schema helper must not create indexes");
}

const platformSupersededDrop = readRepo(
  "crates/utils/rustok-migrations/src/m20261007_000016_drop_sys_events_superseded_indexes.rs",
);
requireText(
  platformSupersededDrop,
  "rustok_outbox::migration::drop_sys_events_superseded_indexes(manager).await",
  "platform migration must drop the superseded sys_events indexes through the owner helper",
);
requireText(
  platformSupersededDrop,
  "rustok_outbox::migration::create_sys_events_superseded_indexes(manager).await",
  "the superseded index drop must be reversible",
);
requireText(
  outboxMigration,
  "pub async fn drop_sys_events_superseded_indexes(",
  "outbox superseded index drop helper",
);
requireText(
  platformMigrator,
  "mod m20261007_000016_drop_sys_events_superseded_indexes;",
  "platform superseded index migration module",
);
requireText(
  platformMigrator,
  "m20261007_000016_drop_sys_events_superseded_indexes::Migration,",
  "platform superseded index migration registration",
);

// --- admin checkout operation list ------------------------------------------
const journal = readRepo("crates/modules/rustok-commerce/src/services/checkout_operation.rs");
requireText(
  journal,
  "checkout_operation::Column::TenantId.eq(tenant_id)",
  "checkout operation listing must stay tenant-scoped",
);
requireText(
  journal,
  "order_by_desc(checkout_operation::Column::UpdatedAt)",
  "checkout operation listing must keep newest-update order",
);
const commerceIndexMigration = readRepo(
  "crates/modules/rustok-commerce/src/migrations/m20261007_000014_add_checkout_operation_admin_list_index.rs",
);
const commerceIndex = commerceIndexMigration.slice(
  commerceIndexMigration.indexOf("async fn up"),
  commerceIndexMigration.indexOf("async fn down"),
);
requireText(
  commerceIndex,
  'name("idx_checkout_operations_tenant_status_updated")',
  "admin checkout operation list index name",
);
for (const column of [
  ".col(CheckoutOperations::TenantId)",
  ".col(CheckoutOperations::Status)",
  ".col(CheckoutOperations::UpdatedAt)",
]) {
  requireText(commerceIndex, column, `admin checkout operation list index column ${column}`);
}
const commerceMigrationsMod = readRepo("crates/modules/rustok-commerce/src/migrations/mod.rs");
requireText(
  commerceMigrationsMod,
  "mod m20261007_000014_add_checkout_operation_admin_list_index;",
  "admin checkout operation list index migration module",
);
requireText(
  commerceMigrationsMod,
  "m20261007_000014_add_checkout_operation_admin_list_index::Migration,",
  "admin checkout operation list index migration registration",
);
requireText(
  commerceMigrationsMod,
  '"m20261007_000014_add_checkout_operation_admin_list_index",',
  "admin checkout operation list index migration dependency",
);

if (failures.length > 0) {
  console.error("money-path query index verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}
console.log("money-path query index verification passed");
