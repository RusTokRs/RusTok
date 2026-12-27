#!/usr/bin/env node

import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

function absolute(relativePath) {
  return path.join(repoRoot, relativePath);
}

function read(relativePath) {
  const filePath = absolute(relativePath);
  if (!existsSync(filePath)) {
    failures.push(`${relativePath}: required file is missing`);
    return "";
  }
  return readFileSync(filePath, "utf8");
}

function requireText(source, marker, message) {
  if (!source.includes(marker)) failures.push(message);
}

function reject(source, pattern, message) {
  if (pattern.test(source)) failures.push(message);
}

function collectRustFiles(relativeRoot) {
  const root = absolute(relativeRoot);
  if (!existsSync(root)) return [];
  const files = [];
  function walk(directory) {
    for (const entry of readdirSync(directory)) {
      const child = path.join(directory, entry);
      if (statSync(child).isDirectory()) walk(child);
      else if (entry.endsWith(".rs")) files.push(child);
    }
  }
  walk(root);
  return files;
}

const modulesPath = "modules.toml";
const distributionCargoPath = "crates/modules/rustok-distribution/Cargo.toml";
const distributionLibPath = "crates/modules/rustok-distribution/src/lib.rs";
const serverCargoPath = "apps/server/Cargo.toml";
const serverRuntimePath = "apps/server/src/services/module_event_dispatcher.rs";
const adminCargoPath = "apps/admin/Cargo.toml";
const storefrontCargoPath = "apps/storefront/Cargo.toml";
const apiCargoPath = "crates/modules/rustok-notifications/embedded/Cargo.toml";
const providerPath = "crates/modules/rustok-notifications/embedded/src/provider.rs";
const keysPath = "crates/modules/rustok-notifications/ports/src/keys.rs";
const forumCargoPath = "crates/modules/rustok-forum/Cargo.toml";
const forumLibPath = "crates/modules/rustok-forum/src/module.rs";
const forumSourcePath = "crates/modules/rustok-forum/src/notification_source.rs";
const runtimeTestPath = "crates/modules/rustok-forum/tests/notification_source_sqlite.rs";
const localPlanPath = "crates/modules/rustok-notifications/docs/implementation-plan.md";

const modules = read(modulesPath);
const distributionCargo = read(distributionCargoPath);
const distributionLib = read(distributionLibPath);
const serverCargo = read(serverCargoPath);
const serverRuntime = read(serverRuntimePath);
const adminCargo = read(adminCargoPath);
const storefrontCargo = read(storefrontCargoPath);
const apiCargo = read(apiCargoPath);
const provider = read(providerPath);
const keys = read(keysPath);
const forumCargo = read(forumCargoPath);
const forumLib = read(forumLibPath);
const forumSource = read(forumSourcePath);
const runtimeTest = read(runtimeTestPath);
const localPlan = read(localPlanPath);

requireText(modules, 'notifications = { crate = "rustok-notifications"', `${modulesPath}: optional notifications module is not composed`);
const defaultEnabled = modules.match(/default_enabled\s*=\s*\[([^\]]*)\]/s)?.[1] ?? "";
if (/notifications/.test(defaultEnabled)) {
  failures.push(`${modulesPath}: notifications must remain tenant-disabled by default`);
}
if (!/registry\.register_package\(\s*rustok_notifications::NotificationsModule,\s*package!\("rustok-notifications"\),?\s*\)/.test(distributionLib)) {
  failures.push(`${distributionLibPath}: owner module and package are not registered together`);
}

for (const [source, marker, message] of [
  [distributionCargo, 'mod-notifications = ["dep:rustok-notifications"]', `${distributionCargoPath}: distribution feature is missing`],
  [serverCargo, '"mod-notifications"', `${serverCargoPath}: server default composition omits notifications`],
  [serverCargo, 'mod-notifications = ["dep:rustok-notifications"', `${serverCargoPath}: server feature does not own the notifications dependency`],
  [serverRuntime, 'materialize_notification_source_registry', `${serverRuntimePath}: deferred providers are not materialized`],
  [serverRuntime, 'apply_to_host_runtime', `${serverRuntimePath}: provider factories do not receive neutral host context`],
  [adminCargo, 'rustok-notifications-admin', `${adminCargoPath}: notifications admin package is not composed`],
  [storefrontCargo, 'rustok-notifications-storefront', `${storefrontCargoPath}: notifications storefront package is not composed`],
  [apiCargo, 'rustok-api =', `${apiCargoPath}: server contract cannot use HostRuntimeContext`],
]) {
  requireText(source, marker, message);
}

for (const marker of [
  "trait NotificationSourceProviderFactory",
  "NotificationSourceFactoryRegistry",
  "register_notification_source_provider_factory",
  "materialize_notification_source_registry",
  "FactorySourceMismatch",
  "FactoryBuild",
]) {
  requireText(provider, marker, `${providerPath}: missing deferred provider invariant ${marker}`);
}
reject(provider.split("#[cfg(test)]")[0], /DatabaseConnection|sea_orm::|forum_domain_event/, `${providerPath}: neutral factory contract exposes source persistence`);
requireText(keys, "safe_route_query", `${keysPath}: target route query policy is not bounded`);
reject(keys, /url::Url|reqwest/, `${keysPath}: safe internal route validation must not become an external URL resolver`);

const forumProductionCargo = forumCargo.split("[dev-dependencies]")[0];
requireText(forumProductionCargo, "rustok-notifications-ports", `${forumCargoPath}: Forum must depend on the portable contract`);
requireText(forumProductionCargo, "rustok-notifications-embedded", `${forumCargoPath}: Forum must use native registration`);
reject(forumProductionCargo, /rustok-notifications\s*(?:\.workspace)?\s*=/, `${forumCargoPath}: Forum must not depend on Notifications owner root`);
reject(forumProductionCargo, /rustok-notifications\s*=\s*\{[^}]*features\s*=\s*\[[^\]]*"server"/, `${forumCargoPath}: Forum production code depends on the notifications server feature`);
requireText(forumLib, "register_notification_source_provider_factory", `${forumLibPath}: Forum does not publish its source factory`);

for (const marker of [
  "forum.topic.created",
  "StorageScope::try_from(event.tenant_id())",
  ".rows::<forum_domain_event::Entity>()",
  "forum_domain_event::Column::EventId.eq(event.event_id())",
  // Durability invariants, pinned as the code that enforces them rather than as the prose comment the
  // provider used to carry: the journal row is matched on the exact sequence number (with the semantic
  // revision fallback for mention events), and visibility is decided by the audience owner instead of
  // this provider reading channel-access or audience-policy tables itself.
  "if requested_revision != persisted.sequence_no",
  "requested_revision != semantic_revision",
  "TopicStatus::Open",
  ".visibility_service()",
  ".is_topic_visible(storage.for_adapter(), topic_id, None, viewer)",
  "NotifyNewTopics.eq(true)",
  "ForumSubscriptionLevel::Muted",
  "request.bounded_limit()",
  "limit((limit + 1) as u64)",
  "NotificationAudienceCursor::new",
  "NotificationOpenAuthorization::Unavailable",
  "/modules/forum?category={}&topic={}",
  "Internal { retryable: true }",
]) {
  requireText(forumSource, marker, `${forumSourcePath}: missing source-provider invariant ${marker}`);
}
reject(forumSource, /rustok_notifications::(?:entities|candidate|fanout|inbox|worker|service|migrations|Notification[s]?Service)|source_inbox|fanout_job/i, `${forumSourcePath}: Forum imports the notifications owner persistence`);
reject(forumSource, /email_address|phone_number|smtp|rendered_html/i, `${forumSourcePath}: Forum source leaks channel/contact/rendered data`);

for (const marker of [
  "notifications owner is absent",
  "NotificationsModule",
  "materialize_notification_source_registry",
  "limit: 1",
  "cross-tenant authorization should fail closed",
  "HostRuntimeContext::new(missing_journal_db)",
  "Database::connect(\"sqlite::memory:\")",
  "retryable: true",
]) {
  requireText(runtimeTest, marker, `${runtimeTestPath}: missing executable profile evidence ${marker}`);
}

for (const filePath of collectRustFiles("crates/modules/rustok-forum/src/services")) {
  const source = readFileSync(filePath, "utf8");
  if (/rustok_notifications::/.test(source)) {
    failures.push(`${path.relative(repoRoot, filePath)}: Forum command service calls the notifications owner synchronously`);
  }
}

requireText(localPlan, "Delivered in `NOTIFY-00B`", `${localPlanPath}: NOTIFY-00B delivery is not recorded`);
requireText(localPlan, "remains `in_progress` until maintainer-run verification", `${localPlanPath}: canonical promotion must remain verification-gated`);

if (failures.length > 0) {
  console.error("notifications runtime verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("notifications runtime verification passed");
