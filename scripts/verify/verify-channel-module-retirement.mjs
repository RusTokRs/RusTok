#!/usr/bin/env node
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import path from "node:path";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (file) => readFileSync(path.join(root, file), "utf8");
const migration = read("crates/modules/rustok-channel/src/migrations/m20261224_000024_retire_channel_module_bindings.rs");
const inventory = read("crates/modules/rustok-channel/src/migrations/mod.rs");
const runtime = read("apps/server/src/services/artifact_runtime.rs");
const policy = read("apps/server/src/services/effective_module_policy.rs");
const dto = read("crates/modules/rustok-channel/src/dto/mod.rs");
const errors = [];
const requireText = (s, v) => { if (!s.includes(v)) errors.push(v); };
for (const marker of [
  "LOCK TABLE channel_module_bindings IN SHARE ROW EXCLUSIVE MODE",
  "UPDATE channel_module_bindings SET settings = settings WHERE 0",
  "is_enabled IS NOT TRUE OR settings IS DISTINCT FROM '{}'::jsonb",
  "json_valid(settings) THEN json(settings) <> '{}'",
  "if blocked != 0",
  "txn.rollback().await?",
  "BEFORE INSERT OR UPDATE ON channel_module_bindings",
  "BEFORE INSERT ON channel_module_bindings",
  "BEFORE UPDATE ON channel_module_bindings",
]) requireText(migration, marker);
requireText(inventory, "Box::new(m20261224_000024_retire_channel_module_bindings::Migration)");
if (migration.indexOf("if blocked != 0") > migration.indexOf("txn.execute_unprepared(freeze)"))
  errors.push("legacy review must precede freeze");
const host = read("apps/server/src/host.rs");
requireText(host, "rustok_channel::migrations::require_module_binding_retirement(&db)");
requireText(migration, "WHERE version = $1");
requireText(migration, "tgenabled IN ('O', 'A')");
requireText(migration, "if observed != expected");
requireText(migration, "journal without freeze is not sufficient");
if (host.indexOf("require_module_binding_retirement(&db)") > host.indexOf("configure_late_observation_store(&db"))
  errors.push("Channel cutover proof must precede application startup");
if (runtime.includes("require_retired_module_policy")) errors.push("Artifact serving must not load retired Channel bindings");
requireText(runtime, "selected != request.selected_channel_id");
requireText(runtime, "require_resolution_invalidation_generation_on(tx, self.generation)");
if (runtime.includes("ModuleEffectivePolicyChannelInput") || runtime.includes(".module_bindings"))
  errors.push("artifact serving must not compose Channel module bindings");
if (dto.includes("module_bindings:") || dto.includes("available_modules:")) errors.push("Retired Channel policy must not appear in runtime DTOs");
const archive = read("crates/modules/rustok-channel/src/migrations/m20261224_000025_archive_channel_module_bindings.rs");
for (const marker of ["CREATE TABLE retired_channel_module_bindings AS SELECT", "DROP TABLE channel_module_bindings", "LOCK TABLE channel_module_bindings IN ACCESS EXCLUSIVE MODE", "check_neutral(&txn, false)", "original", "BEFORE INSERT OR UPDATE OR DELETE OR TRUNCATE", "recorded != 2", "archive has deleted identities"]) requireText(archive, marker);
requireText(inventory, "m20261224_000025_archive_channel_module_bindings::require_archive(db)");
const serving = policy.split("pub(crate) async fn resolve_artifact_serving(")[1]?.split("pub async fn resolve_view(")[0] ?? "";
if (!/artifact_serving_policy_for_context\(\s*tenant_id,\s*supported_payload_kinds,\s*Some\(maintenance\)/.test(serving))
  errors.push("artifact module policy must be platform/tenant only");
const modulePolicy = read("crates/modules/rustok-modules/src/policy.rs");
if (modulePolicy.includes("pub struct ModuleEffectivePolicyChannelInput") ||
    modulePolicy.includes("let channel_bindings =") ||
    modulePolicy.includes("facts.push(ModuleEffectivePolicyFact::ChannelBinding")) {
  errors.push("Module Manager must no longer evaluate Channel module policy");
}
requireText(modulePolicy, "channel: Option<()>");
requireText(modulePolicy, "channel: None,");
const commerce = read("crates/modules/rustok-commerce/src/storefront_channel.rs");
const buyer = commerce.split("async fn admit_buyer_modules(")[1]?.split("/// Resolve saved Cart selectors")[0] ?? "";
const stored = commerce.split("async fn resolve_saved_checkout_channel_with_port(")[1]?.split("#[cfg(test)]")[0] ?? "";
requireText(buyer, "SharedModuleEffectivePolicyReader");
requireText(buyer, "require_buyer_modules(host, request, modules)");
requireText(buyer, ".all_enabled_for(request, modules)");
requireText(stored, "resolve_verified_active_selection(");
const selection = read("crates/modules/rustok-channel/ports/src/active_selection.rs");
requireText(selection, "identity.tenant_id != tenant_id");
requireText(selection, "channel.selection_projection_invalid");
if (buyer.includes("is_tenant_module_enabled(") || buyer.includes("is_public_module_available(") || stored.includes("permits_modules")) {
  errors.push("Buyer or saved checkout still delegates module authority to Channel or raw override rows");
}
const searchPublication = read("crates/modules/rustok-search/src/publication_audience.rs");
const localizedPublic = read("crates/modules/rustok-distribution/src/localized_record_index/public_reader.rs");
for (const source of [searchPublication, localizedPublic]) {
  requireText(source, "SharedModuleEffectivePolicyReader");
  requireText(source, "resolve_verified_active_selection(");
  requireText(source, "ChannelSelection::IdAndSlug");
  if (source.includes("ChannelPublicModuleReadPort")) errors.push("Search public audience still relies on Channel module policy");
}
const activeTransaction = read("crates/modules/rustok-channel/src/services/channel_service/active_identity_transaction.rs");
for (const marker of ["ChannelActiveIdentityTransactionReadPort", "Column::IsActive.eq(true)", "channel_index_tombstones", "if revision < minimum", "if !active", "CHANNEL_ACTIVE_SELECTION_CLAIM"]) requireText(activeTransaction, marker);
if (activeTransaction.includes("module_slug") || activeTransaction.includes("channel_module_bindings")) errors.push("Transaction identity must not query module policy");
requireText(read("crates/modules/rustok-product/src/search_projection.rs"), ".is_active_identity_in(");
requireText(read("crates/modules/rustok-distribution/src/product_search.rs"), ".current_active_channel_slug_in(");
if (errors.length) {
  console.error("Channel retirement verification failed:", errors.join("\n"));
  process.exit(1);
}
console.log("Channel retirement preflight, storage freeze and artifact identity boundary verified");
