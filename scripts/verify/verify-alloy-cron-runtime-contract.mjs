import { readFileSync } from "node:fs";

const source = (path) => readFileSync(new URL("../../" + path, import.meta.url), "utf8");
const requireText = (body, marker) => {
  if (!body.includes(marker)) throw new Error("Missing Alloy cron contract: " + marker);
};
const forbid = (body, marker) => {
  if (body.includes(marker)) throw new Error("Unexpected Alloy cron contract: " + marker);
};

const module = source("crates/modules/alloy/src/module.rs");
const runtime = source("crates/modules/alloy/src/runtime.rs");
const durable = source("crates/modules/alloy/src/scheduler/durable.rs");
const embedded = source("crates/modules/alloy/src/scheduler/runner.rs");
const migration = source("crates/modules/alloy/src/migrations/m20261223_000012_add_alloy_cron_cursor.rs");
for (const marker of ["ModuleWorkRegistrations", "AlloyWorkRegistration"]) requireText(module, marker);
for (const marker of ["tokio::spawn", "scheduler.start()"]) forbid(runtime, marker);
for (const marker of [
  "ModuleWorkPoller for AlloyCronPoller", "scheduler.worker_enabled(ALLOY_CRON_WORKER)",
  "SharedModuleEffectivePolicyReader", "decision.module_slug == \"alloy\" && decision.enabled",
  "lock_script(&tx, script)", "query.lock_exclusive()", "prior.scheduled_at >= slot",
  "prior.completed_at.is_none()", "has_terminal_log(", "tx.commit().await?",
  "ctx.execution_id = execution_id", "ScriptExecutor::new", "recover_completed",
  "durable_claim_fences_same_slot_and_unresolved_effect_after_restart",
  "simultaneous_claims_elect_at_most_one_dispatch", "changed_or_disabled_script_cannot_claim_an_old_snapshot",
]) requireText(durable, marker);
forbid(durable, "tokio::time::interval");
forbid(embedded, "tokio::time::interval");
requireText(embedded, ".run_until_stopped(receiver");
requireText(migration, "alloy_cron_cursors");
requireText(migration, "completed_at IS NULL");
const review = source("crates/modules/alloy/src/scheduler/review.rs");
const reviewMigration = source("crates/modules/alloy/src/migrations/m20261223_000013_create_alloy_cron_reviews.rs");
const http = source("crates/modules/alloy/src/controllers/mod.rs");
const graphqlQuery = source("crates/modules/alloy/src/graphql/query.rs");
const graphqlMutation = source("crates/modules/alloy/src/graphql/mutation.rs");
for (const marker of [
  "Permission::SCRIPTS_MANAGE", "auth.human_user_id()", "command.prior_worker_fenced",
  "cursor::Column::TenantId.eq(tenant)", "cursor::Column::ExecutionId.eq(command.execution_id)",
  "cursor::Column::CompletedAt.is_null()", "decision::ActiveModel", "has_terminal_log(&tx",
  "tx.commit().await?", "operator_review_is_tenant_bound_fenced_and_idempotent_without_replay",
  "graphql_cron_review_requires_only_owner_storage_not_a_live_sandbox"
]) requireText(review, marker);
forbid(review, "ScriptExecutor");
requireText(reviewMigration, "Alloy cron review evidence must be preserved");
requireText(http, "/api/alloy/cron/claims/close");
requireText(graphqlQuery, "async fn alloy_cron_claims");
requireText(graphqlMutation, "async fn close_alloy_cron_claim");
console.log("Alloy shared cron registration, durable fence, lifecycle and operator review contracts passed");
