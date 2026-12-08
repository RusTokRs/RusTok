#!/usr/bin/env node

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { requireProse } from "./lib/forum-source-verification.mjs";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

function read(relativePath) {
  const absolute = path.join(repoRoot, relativePath);
  if (!existsSync(absolute)) {
    failures.push(`${relativePath}: required file is missing`);
    return "";
  }
  return readFileSync(absolute, "utf8");
}

function requireText(source, marker, message) {
  if (!source.includes(marker)) failures.push(message);
}

function rejectText(source, marker, message) {
  if (source.includes(marker)) failures.push(message);
}

const contractPath =
  "crates/modules/rustok-forum/contracts/forum-notification-inbox-group-summaries.json";
const contract = JSON.parse(read(contractPath) || "{}");
const owner = read(contract.notifications_owner_file ?? "");
const openOwner = read(contract.notifications_open_owner_file ?? "");
const entity = read(contract.notifications_entity_file ?? "");
const indexMigration = read(contract.notifications_index_migration_file ?? "");
const migrationRegistry = read(contract.notifications_migration_registry ?? "");
const library = read(contract.notifications_lib_file ?? "");
const moduleFile = read(contract.notifications_module_file ?? "");
const readme = read(contract.notifications_readme ?? "");
const liveContract = read(contract.notifications_live_contract ?? "");
const localPlan = read(contract.notifications_local_plan ?? "");
const proof = read(contract.sqlite_proof ?? "");
const upstream = JSON.parse(read(contract.upstream_contract ?? "") || "{}");
const note = read(contract.owner_note ?? "");
const plan = read(contract.canonical_plan ?? "");

if (contract.schema_version !== 1) {
  failures.push("group-summary contract must use schema_version=1");
}
if (contract.task !== "FORUM-20AE" || contract.upstream_task !== "FORUM-20AD") {
  failures.push("group-summary contract must connect FORUM-20AD/20AE");
}
if (contract.verification?.execution_status !== "not_run_by_implementation_agent") {
  failures.push("group-summary contract must not claim unexecuted evidence");
}

for (const key of [
  "bounded_group_summary_owner",
  "nonnil_owner_identity_validation",
  "nonarchived_group_selection",
  "latest_row_per_group",
  "stable_latest_tie_breaker",
  "exact_nonarchived_item_count",
  "exact_unread_count",
  "authorized_latest_item_projection",
  "recipient_privacy_before_source",
  "shared_page_bounds",
  "shared_versioned_cursor",
  "internal_raw_group_progress",
  "visible_group_progress_cursor",
  "all_group_members_reauthorized",
  "visible_lookahead",
  "retryable_failure_aborts_page",
  "missing_foreign_archived_empty",
  "dedicated_partial_summary_index",
  "no_route_or_structural_target_exposure",
  "inbox_state_unchanged",
  "delivery_attempts_unchanged",
  "sqlite_contract_proof",
  "owner_contract_note",
  "live_contract_synchronized",
]) {
  if (contract.composition?.[key] !== true) {
    failures.push(`group-summary contract must record ${key}`);
  }
}
for (const key of [
  "raw_group_progress_cursor",
  "sparse_group_pages",
  "group_level_state_commands",
  "external_transport_adapter",
  "grouped_ui",
]) {
  if (contract.composition?.[key] !== false) {
    failures.push(`group-summary contract must keep ${key} false`);
  }
}
if (
  !contract.not_delivered?.includes(
    "group-level mark-read mark-unread and archive commands",
  )
) {
  failures.push("group-level state commands must remain open");
}

const sync = contract.canonical_plan_sync ?? {};
if (sync.required_ledger_through !== "FORUM-20AE") {
  failures.push("canonical ledger must be required through FORUM-20AE");
}
if (sync.status === "pending") {
  if (sync.current_plan_through !== "FORUM-20G") {
    failures.push("pending canonical plan sync must identify FORUM-20G");
  }
  requireText(plan, "FORUM-20A-G provide", "pending canonical plan sync must remain grounded through G");
  rejectText(plan, "### Delivered in `FORUM-20AE`", "canonical plan sync status is stale");
}

const localSync = contract.notifications_local_plan_sync ?? {};
if (localSync.required_ledger_through !== "FORUM-20AE") {
  failures.push("Notifications local ledger must be required through FORUM-20AE");
}
if (localSync.status === "pending") {
  if (localSync.current_plan_through !== "FORUM-20AA") {
    failures.push("pending Notifications local-plan sync must identify FORUM-20AA");
  }
  requireText(localPlan, "### `FORUM-20AA`", "pending Notifications local-plan sync must remain grounded through AA");
  rejectText(localPlan, "### `FORUM-20AE`", "Notifications local-plan sync status is stale");
}

for (const marker of [
  "pub struct NotificationInboxGroupSummaryRequest",
  "pub struct NotificationInboxGroupSummary",
  "pub group_key: String",
  "pub item_count: u64",
  "pub unread_count: u64",
  "pub latest_item: NotificationInboxItem",
  "pub struct NotificationInboxGroupSummaryPage",
  "pub struct NotificationInboxGroupSummaryService",
  "NotificationInboxOpenService::new",
  "validate_request(&request)?",
  ".map(decode_inbox_cursor)",
  "DEFAULT_NOTIFICATION_INBOX_PAGE_SIZE",
  "MAX_NOTIFICATION_INBOX_PAGE_SIZE",
  "latest.group_key IS NOT NULL",
  "latest.state <> 'archived'",
  ".filter(notification::Column::State.ne(NotificationState::Archived))",
  "if stored.state == NotificationState::Unread",
  "NOT EXISTS",
  "newer.created_at > latest.created_at",
  "newer.created_at = latest.created_at AND newer.id > latest.id",
  "ORDER BY latest.created_at DESC, latest.id DESC",
  "groups.len() > limit",
  "groups.truncate(limit)",
  "encode_summary_cursor(&group.latest_item.created_at, group.latest_item.id)",
  ".scan_authorized_rows(",
  "summary_position(&summary)",
  "notification inbox group summary identity must not be nil",
]) {
  requireText(owner, marker, `group-summary owner is missing ${marker}`);
}
for (const forbidden of [
  "update_many()",
  "ActiveModel {",
  "delivery_attempt::",
  "NotificationInboxStateService",
  "NotificationTargetRoute",
]) {
  rejectText(owner, forbidden, `group-summary owner must not use ${forbidden}`);
}

const rawQuery = owner.indexOf("self.load_raw_page(&request, raw_cursor.as_ref()).await?");
const authorize = owner.indexOf("self.visible_summary(&request, row).await?");
if (rawQuery < 0 || authorize < 0 || rawQuery >= authorize) {
  failures.push("group-summary owner must select bounded raw groups before authorization");
}
rejectText(owner, "AS item_count", "group-summary owner must not expose raw aggregate counts");
rejectText(owner, "AS unread_count", "group-summary owner must not expose raw unread totals");
requireText(openOwner, "pub(crate) async fn scan_authorized_rows(", "shared authorization scan missing");
requireText(openOwner, "accept(stored)?", "only authorized rows may enter aggregates");

for (const marker of [
  "pub struct NotificationInboxOpenService",
  ".policy",
  ".evaluate(NotificationRecipientPolicyRequest",
  ".registry",
  ".authorize_target_open(AuthorizeNotificationTargetRequest",
]) {
  requireText(openOwner, marker, `open owner is missing ${marker}`);
}
const privacy = openOwner.indexOf(".evaluate(NotificationRecipientPolicyRequest");
const source = openOwner.indexOf(".authorize_target_open(AuthorizeNotificationTargetRequest");
if (privacy < 0 || source < 0 || privacy >= source) {
  failures.push("group summaries must preserve recipient privacy before source authorization");
}

requireText(entity, "pub group_key: Option<String>", "notification entity must retain group_key");
for (const marker of [
  "pub struct Migration",
  "DatabaseBackend::Postgres | DatabaseBackend::Sqlite",
  "CREATE INDEX IF NOT EXISTS idx_notifications_group_summary",
  "ON notifications (tenant_id, recipient_id, created_at DESC, id DESC, group_key)",
  "WHERE group_key IS NOT NULL AND state <> 'archived'",
  "DROP INDEX IF EXISTS idx_notifications_group_summary",
]) {
  requireText(indexMigration, marker, `group-summary index migration is missing ${marker}`);
}

for (const marker of [
  "mod m20260726_000016_add_notification_group_summary_index;",
  "Box::new(m20260726_000016_add_notification_group_summary_index::Migration)",
  '"m20260726_000016_add_notification_group_summary_index"',
  'vec!["m20260726_000015_populate_notification_group_keys"]',
]) {
  requireText(migrationRegistry, marker, `migration registry is missing ${marker}`);
}

for (const marker of [
  "mod inbox_group_summary;",
  "NotificationInboxGroupSummary",
  "NotificationInboxGroupSummaryPage",
  "NotificationInboxGroupSummaryRequest",
  "NotificationInboxGroupSummaryService",
]) {
  requireText(library, marker, `public library is missing ${marker}`);
}

// The module self-test must count exactly the migrations and dependency descriptors the registry
// declares. Deriving the number keeps the check honest when a migration is added instead of
// pinning today's total.
const declaredMigrations = (
  migrationRegistry.match(/Box::new\(m\d{8}_\d{6}_[a-z0-9_]+::Migration\)/g) ?? []
).length;
const declaredDependencies = (
  migrationRegistry.match(/MigrationDependencyDescriptor::new\(/g) ?? []
).length;
if (declaredMigrations === 0 || declaredMigrations !== declaredDependencies) {
  failures.push(
    `migration registry declares ${declaredMigrations} migrations but ${declaredDependencies} dependency descriptors`,
  );
}
requireText(
  moduleFile,
  `assert_eq!(module.migrations().len(), ${declaredMigrations})`,
  `module self-test must assert ${declaredMigrations} migrations`,
);
requireText(
  moduleFile,
  `assert_eq!(module.migration_dependencies().len(), ${declaredDependencies})`,
  `module self-test must assert ${declaredDependencies} migration dependencies`,
);

for (const marker of [
  "summaries_count_authorized_rows_and_use_visible_lookahead",
  "mixed_visibility_groups_hide_revoked_counts_and_raw_cursor_positions",
  "missing_foreign_archived_and_invalid_summary_requests_fail_closed",
  "retryable_summary_authorization_failure_aborts_without_partial_result_or_mutation",
  "group_summary_limits_reuse_shared_inbox_bounds",
  "assert_eq!(first.groups[0].item_count, 3)",
  "assert_eq!(first.groups[0].unread_count, 1)",
  "assert_eq!(first.groups[0].latest_item.id, Uuid::from_u128(108))",
  "assert_eq!(second.groups[0].item_count, 2)",
  "assert!(!second.has_more)",
  "Some(\"invalid-cursor\".to_string())",
  "delivery_attempt::Entity::find()",
]) {
  requireText(proof, marker, `SQLite group-summary proof is missing ${marker}`);
}

for (const marker of [
  "# FORUM-20AE bounded notification group summaries",
  "NotificationInboxGroupSummaryService",
  "item_count",
  "unread_count",
  "latest_item",
  "idx_notifications_group_summary",
  "tests/inbox_group_summary_sqlite.rs",
]) {
  requireText(note, marker, `owner note is missing ${marker}`);
}

for (const marker of [
  "NotificationInboxGroupSummaryService",
  "ordered PostgreSQL/SQLite migrations",
  "m20260726_000016_add_notification_group_summary_index",
  "tests/inbox_group_summary_sqlite.rs",
  "bounded exact-group state commands",
]) {
  requireProse(failures, readme, marker, "notifications README");
}

for (const marker of [
  "Seven ordered module-local PostgreSQL/SQLite migrations",
  "NotificationInboxSelectedStateService",
  "NotificationInboxGroupListService",
  "NotificationInboxGroupSummaryService",
  "idx_notifications_group_summary",
  "inbox_group_summary_sqlite",
  "FORUM-20R/20S/20T/20U/20V/20W/20X/20Y/20Z/20AA/20AB/20AC/20AD/20AE",
]) {
  requireText(liveContract, marker, `notifications live contract is missing ${marker}`);
}
rejectText(
  liveContract,
  "Five module-local PostgreSQL/SQLite migrations",
  "notifications live contract must not retain the five-migration claim",
);
rejectText(
  liveContract,
  "arbitrary selected-ID bulk mutations plus grouped views",
  "notifications live contract must not retain delivered selected/grouped residuals",
);

if (
  upstream.schema_version !== 1 ||
  upstream.task !== "FORUM-20AD" ||
  upstream.composition?.owner_level_group_key_population !== true ||
  upstream.composition?.grouped_aggregate_summary !== false ||
  upstream.composition?.group_unread_total !== false ||
  upstream.composition?.latest_item_projection !== false ||
  !upstream.not_delivered?.includes(
    "grouped aggregate summaries unread totals and latest-item projections",
  )
) {
  failures.push("FORUM-20AE must close the FORUM-20AD grouped-summary residual");
}

if (failures.length > 0) {
  console.error("Forum notification inbox group-summary verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Forum notification inbox group-summary contract is source-ready.");
