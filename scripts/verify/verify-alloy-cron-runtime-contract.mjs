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
console.log("Alloy shared cron registration, durable fence and lifecycle contracts passed");
