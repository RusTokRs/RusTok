#!/usr/bin/env node
/**
 * Static pins for the channel lifecycle invariants introduced by migration
 * `m20261126_000013` and the writes that rely on them.
 *
 * The module has no Rust toolchain in this sandbox, so nothing here executes the
 * migration or the service: the script is a *text* contract that fails when the
 * structural guarantee (partial unique indexes, composite FK, retired `status`
 * column) or the write ordering that keeps those indexes satisfied is edited
 * away. Runtime proof still needs `cargo test` against PostgreSQL and SQLite.
 */

import { readFileSync, readdirSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");

const MIGRATION =
  "crates/modules/rustok-channel/src/migrations/m20261126_000013_channel_lifecycle_invariants.rs";
const TARGET_IDENTITY_MIGRATION =
  "crates/modules/rustok-channel/src/migrations/m20261213_000018_unique_channel_target_identity.rs";
const SERVICE = "crates/modules/rustok-channel/src/services/channel_service.rs";
const ERROR = "crates/modules/rustok-channel/src/error.rs";
const PORTS = "crates/modules/rustok-channel/src/ports.rs";
const ENTITY_CHANNEL = "crates/modules/rustok-channel/src/entities/channel.rs";
const ENTITY_TARGET = "crates/modules/rustok-channel/src/entities/channel_target.rs";
const CONTROLLER = "apps/server/src/controllers/channel.rs";
const COMMERCE_STORE = "crates/modules/rustok-commerce/src/controllers/store/mod.rs";

const problems = [];
const read = (relativePath) => {
  try {
    return readFileSync(path.join(repoRoot, relativePath), "utf8");
  } catch (error) {
    problems.push(`cannot read ${relativePath}: ${error.message}`);
    return "";
  }
};

const requireText = (source, needle, label) => {
  if (!source.includes(needle)) problems.push(`${label}: missing \`${needle}\``);
};
const requirePattern = (source, pattern, label) => {
  if (!pattern.test(source)) problems.push(`${label}: missing /${pattern.source}/`);
};
const requireOrder = (source, earlier, later, label) => {
  const earlierIndex = source.indexOf(earlier);
  const laterIndex = source.indexOf(later);
  if (earlierIndex < 0) problems.push(`${label}: missing \`${earlier}\``);
  else if (laterIndex < 0) problems.push(`${label}: missing \`${later}\``);
  else if (earlierIndex > laterIndex)
    problems.push(`${label}: \`${later}\` must follow \`${earlier}\``);
};
const functionBody = (source, signature, terminator = "\n    }") => {
  const start = source.indexOf(signature);
  if (start < 0) {
    problems.push(`missing function \`${signature}\``);
    return "";
  }
  const end = source.indexOf(terminator, start);
  return end < 0 ? source.slice(start) : source.slice(start, end);
};

// ---------------------------------------------------------------------------
// Migration: the invariants themselves, on both supported backends.
// ---------------------------------------------------------------------------
const migration = read(MIGRATION);
const sqliteArmIndex = migration.indexOf("DatabaseBackend::Sqlite =>");
const postgresUp = sqliteArmIndex < 0 ? "" : migration.slice(0, sqliteArmIndex);
const sqliteUp = sqliteArmIndex < 0 ? "" : migration.slice(sqliteArmIndex);
if (sqliteArmIndex < 0) problems.push("migration must handle SQLite explicitly");

const partialIndexes = [
  ["uq_channels_tenant_default", "WHERE is_default", "WHERE is_default = 1"],
  [
    "uq_channel_resolution_policy_sets_tenant_active",
    "WHERE is_active",
    "WHERE is_active = 1",
  ],
  [
    "uq_channel_targets_tenant_host",
    "WHERE target_type = 'web_domain'",
    "WHERE target_type = 'web_domain'",
  ],
  ["uq_channel_targets_channel_primary", "WHERE is_primary", "WHERE is_primary = 1"],
];

for (const [name, postgresPredicate, sqlitePredicate] of partialIndexes) {
  const declaration = `CREATE UNIQUE INDEX IF NOT EXISTS ${name}`;
  const statement = new RegExp(
    `CREATE UNIQUE INDEX IF NOT EXISTS ${name}\\s+ON [^;]+;`,
    "s",
  );
  for (const [half, predicate, backend] of [
    [postgresUp, postgresPredicate, "postgres"],
    [sqliteUp, sqlitePredicate, "sqlite"],
  ]) {
    const match = half.match(statement);
    if (!match) problems.push(`${backend} up() must create ${declaration}`);
    else if (!match[0].includes(predicate))
      problems.push(`${backend} up() must keep ${name} partial (${predicate})`);
  }
}

// Non-web identities have their own channel-scoped partial uniqueness rule.
const identityMigration = read(TARGET_IDENTITY_MIGRATION);
requirePattern(identityMigration,
  /CREATE UNIQUE INDEX uq_channel_targets_channel_identity\s+ON channel_targets \(channel_id, target_type, value\)\s+WHERE target_type <> 'web_domain'/,
  "non-web target identity is channel-scoped in storage");
requireText(identityMigration, "DROP INDEX uq_channel_targets_channel_identity", "identity migration down() removes the index");

// Legacy rows are repaired before the indexes exist, otherwise creating them on
// a database written by the old code fails.
const repairs = [
  ["ranked_defaults", "uq_channels_tenant_default"],
  ["ranked_claims", "uq_channel_targets_tenant_host"],
  ["ranked_primary", "uq_channel_targets_channel_primary"],
  ["ranked_active_sets", "uq_channel_resolution_policy_sets_tenant_active"],
];
for (const [half, backend] of [
  [postgresUp, "postgres"],
  [sqliteUp, "sqlite"],
]) {
  for (const [repair, index] of repairs) {
    requireOrder(half, repair, `CREATE UNIQUE INDEX IF NOT EXISTS ${index}`, `${backend} up() repair order`);
  }
}

// Tenant-scoped target claims: denormalized tenant, NOT NULL, composite FK.
requireText(postgresUp, "ALTER TABLE channel_targets ADD COLUMN IF NOT EXISTS tenant_id UUID;", "postgres up() target tenant column");
requireText(postgresUp, "ALTER COLUMN tenant_id SET NOT NULL;", "postgres up() target tenant NOT NULL");
requireText(postgresUp, "CREATE UNIQUE INDEX IF NOT EXISTS uq_channels_tenant_id_id", "postgres up() composite FK target index");
requirePattern(
  postgresUp,
  /FOREIGN KEY \(tenant_id, channel_id\)\s+REFERENCES channels \(tenant_id, id\)\s+ON DELETE CASCADE;/,
  "postgres up() composite tenant/channel FK",
);
requireText(sqliteUp, "ALTER TABLE channel_targets ADD COLUMN tenant_id TEXT;", "sqlite up() target tenant column");
requireText(sqliteUp, "duplicate column", "sqlite up() tolerates an existing tenant_id column");
requirePattern(
  sqliteUp,
  /SET tenant_id = \(\s*SELECT channel\.tenant_id FROM channels AS channel/,
  "sqlite up() backfills target tenant",
);

// The retired column.
requireText(postgresUp, "ALTER TABLE channels DROP COLUMN IF EXISTS status;", "postgres up() retires channels.status");
requireText(sqliteUp, "ALTER TABLE channels DROP COLUMN status;", "sqlite up() retires channels.status");
requireText(sqliteUp, "no such column", "sqlite up() tolerates engines without DROP COLUMN");

const down = migration.slice(migration.indexOf("async fn down"));
if (!down) problems.push("migration must implement down()");
for (const index of [
  "uq_channels_tenant_default",
  ...partialIndexes.map(([name]) => name).filter((name) => name !== "uq_channels_tenant_default"),
  "uq_channels_tenant_id_id",
]) {
  requireText(down, `DROP INDEX IF EXISTS ${index};`, "down() drops index");
}
requireText(down, "ALTER TABLE channel_targets DROP COLUMN tenant_id;", "down() removes target tenant");
requireText(down, "no such column", "down() tolerates engines without DROP COLUMN");
requireText(down, "ColumnDef::new(Channels::Status)", "down() restores channels.status");

// ---------------------------------------------------------------------------
// Owner writes: the ordering and conflict mapping the indexes require.
// ---------------------------------------------------------------------------
const service = read(SERVICE);

requireText(service, "fn map_unique_violation(", "owner maps lost races");
requireText(service, "ChannelError::Conflict(format!(", "owner returns a typed conflict");

const defaultPromotionPattern =
  /map_unique_violation\(\s*error,\s*"promote the tenant default channel",?\s*\)/;
const defaultPromotion = functionBody(service, "async fn replace_default_channel(");
const lockedPromotion = functionBody(service, "async fn promote_locked_channel(");
const oldestSuccessor = functionBody(service, "async fn lock_oldest_active_successor(");
const activation = functionBody(service, "pub async fn set_channel_active(");
const creation = functionBody(service, "pub async fn create_channel_with_name_locale(");
const missingDefault = functionBody(service, "async fn claim_missing_default_after_write(");
for (const [operation, body, firstWrite] of [
  ["creation", creation, "model.insert(&txn)"],
  ["reactivation", activation, "active.update(&txn).await?"],
]) {
  requireOrder(
    body, firstWrite, "Self::claim_missing_default_after_write(&txn,",
    `${operation} checks for a default only after the transactional write`,
  );
  requireOrder(
    body, "Self::claim_missing_default_after_write(&txn,", "self.publish_index_refresh(&txn,",
    `${operation} publishes the final default state`,
  );
}
requireText(creation, "is_default: Set(false)", "creation must not claim the default before writing");
requireOrder(
  missingDefault, ".one(txn)", "promoted.is_default = Set(true)",
  "a missing default is claimed only after checking in the same transaction",
);

for (const [name, body] of [
  ["promote_locked_channel", lockedPromotion],
  ["claim_missing_default_after_write", missingDefault],
]) {
  requirePattern(body, defaultPromotionPattern, `default promotion must map conflicts in ${name}`);
}
requireText(oldestSuccessor, ".order_by_asc(channel::Column::CreatedAt)", "oldest active channel is selected");
requireText(oldestSuccessor, ".filter(channel::Column::Id.ne(previous_id))", "outgoing default cannot be promoted");
requireText(oldestSuccessor, "Self::lock_channel_selection(txn, selection)", "the successor row is locked before demotion");
for (const [name, firstWrite] of [
  ["set_channel_active", "active.update(&txn)"],
  ["delete_channel", "channel::Entity::delete_many()"],
]) {
  const body = functionBody(service, `pub async fn ${name}(`);
  requireOrder(body, "self.begin_lifecycle_tx(tenant_id)", "Self::load_channel_for_write", `${name} locks the tenant before channel rows`);
  requireOrder(body, "Self::lock_oldest_active_successor(&txn,", firstWrite, `${name} locks the successor before writes`);
  requireOrder(body, firstWrite, "self.promote_locked_channel(&txn, successor,", `${name} must promote the successor after the old default is retired`);
}
const bootstrap = functionBody(service, "pub async fn ensure_initial_default_channel(");
for (const [name, body, lock, firstAction] of [
  ["bootstrap", bootstrap, "self.begin_lifecycle_tx(tenant_id)", ".execute_raw("],
  ["creation", creation, "self.begin_lifecycle_tx(input.tenant_id)", "model.insert(&txn)"],
  ["manual promotion", defaultPromotion, "self.begin_lifecycle_tx(tenant_id)", "Self::load_channel_for_write"],
]) {
  requireOrder(body, lock, firstAction, `${name} follows the tenant lifecycle lock order`);
}
const lifecycleTransaction = functionBody(service, "async fn begin_lifecycle_tx(");
requireText(lifecycleTransaction, "pg_advisory_xact_lock", "PostgreSQL lifecycle updates are serialized until commit");
requireText(lifecycleTransaction, "rustok:channel:lifecycle:", "lifecycle lock is namespaced and tenant-scoped");
const policySites =
  service.match(
    /map_unique_violation\(\s*error,\s*"activate the tenant resolution policy set",?\s*\)/g,
  )?.length ?? 0;
if (policySites < 1) problems.push("policy-set activation must map conflicts");

requireOrder(
  defaultPromotion,
  "Self::lock_channel_selection(&txn, previous)",
  "demoted.update(&txn)",
  "manual default replacement locks the old row before writing",
);
requireOrder(
  defaultPromotion,
  "demoted.update(&txn)",
  "self.promote_locked_channel(&txn, target, now)",
  "manual default replacement demotes the old default before promoting the new one",
);

const policyPromotion = functionBody(service, "pub async fn set_active_resolution_policy_set(");
const createPolicy = functionBody(service, "pub async fn create_resolution_policy_set_with_name_locale(");
requireText(policyPromotion, "self.begin_lifecycle_tx(tenant_id)", "policy-set switches share tenant lifecycle admission");
requireText(createPolicy, "self.begin_lifecycle_tx(input.tenant_id)", "policy-set creation shares tenant lifecycle admission");
requireOrder(policyPromotion, "Self::load_policy_for_write", "Self::demote_active_policy_set", "policy-set activation locks its target before touching the old set");
requireOrder(policyPromotion, "Self::lock_active_policy_set", "Self::demote_active_policy_set", "policy-set activation locks the old set before writing");
requireOrder(policyPromotion, "Self::demote_active_policy_set", "active.is_active = Set(true)", "policy-set activation demotes the previous set before activating the target");
requireOrder(policyPromotion, "self.project_policy_set(&txn, target)", "txn.commit()", "activation reports the state it committed");
requireOrder(createPolicy, "Self::lock_active_policy_set", "Self::demote_active_policy_set", "active policy-set creation locks the old set before writing");
requireOrder(createPolicy, "Self::demote_active_policy_set", ".insert(&txn)", "an active policy set is inserted after prior demotion");
for (const [command, journalWriter] of [
  ["update_channel_with_name_edit", "set_channel_name"],
  ["rename_resolution_policy_set_with_name_edit", "set_policy_name"],
]) {
  requireOrder(
    functionBody(service, `pub async fn ${command}(`), "active.update(&txn)", journalWriter,
    `${command} must acquire resolution generation before the translation clock`,
  );
}
const translationTarget = read("crates/modules/rustok-channel/src/translation_target.rs");
for (const [branch, writer] of [
  ["if let Some(channel) = channel", "set_channel_name("],
  ["if let Some(policy) = policy", "set_policy_name("],
]) {
  requireOrder(functionBody(translationTarget, branch), "active.update(&txn)", writer,
    `Translation's ${writer} must follow the same lock order as admin`);
}

requireOrder(lifecycleTransaction, "self.begin_write_tx(tenant_id)", "pg_advisory_xact_lock", "lifecycle admission uses the shared tenant writer transaction");
requireText(functionBody(service, "pub(crate) async fn begin_write_tx("), "SqliteTransactionMode::Immediate", "SQLite reserves the writer before transaction reads");
// Every compatibility entry point delegates to the same checked owner writer.
const checkedChildWrite = (name, args) => {
  const wrapper = functionBody(service, `pub async fn ${name}(`);
  requireText(wrapper, `self.${name}_checked(${args}, None)`, `${name} delegates to the checked owner writer`);
  const checked = functionBody(service, `pub async fn ${name}_checked(`);
  requireText(checked, `.${name}_for_tenant_checked(`, `${name} trusted compatibility wrapper delegates to scoped owner writer`);
  return functionBody(service, `pub async fn ${name}_for_tenant_checked(`);
};
for (const legacy of ["pub async fn bind_module(", "pub async fn remove_module_binding(", "pub async fn is_module_enabled_for_tenant("]) {
  if (service.includes(legacy)) problems.push("Legacy module authoring or admission survived retirement");
}
requireText(service, "pub(crate) fn normalize_channel_slug(raw: &str)", "Channel owner preserves canonical slug validation");
const childWrites = new Map([
  ["add_target", "channel_id, input"],
  ["update_target", "channel_id, target_id, input"],
  ["delete_target", "channel_id, target_id"],
  ["bind_oauth_app", "channel_id, input"],
  ["revoke_oauth_app_binding", "channel_id, binding_id"],
].map(([name, args]) => [name, checkedChildWrite(name, args)]));
requireOrder(childWrites.get("add_target"), "clear_primary_target(&txn, channel_id, None, now)", ".insert(&txn)", "add_target demotes the previous primary before inserting");
requireOrder(childWrites.get("update_target"), "clear_primary_target(&txn, channel_id, Some(target_id), now)", "active.update(&txn)", "update_target demotes the previous primary before promoting");
const homepageOwner = read("crates/modules/rustok-channel/src/homepage_assignments.rs");
const webRoutingOwner = read("crates/modules/rustok-channel/src/homepage_web_routing.rs");
requireOrder(childWrites.get("delete_target"), ".exec(&txn)", ".remove_target_homepage_profile_on", "target deletion retires its homepage profile after child DML");
requireOrder(childWrites.get("delete_target"), ".remove_target_homepage_profile_on", "txn.commit()", "target profile retirement precedes commit");
requireOrder(childWrites.get("update_target"), "active.update(&txn)", ".remove_target_homepage_profile_on", "target kind change retires its old homepage profile");
requireText(childWrites.get("update_target"), "if type_changed {", "target profile cleanup is limited to a target kind change");
const profileRetirement = functionBody(homepageOwner, "pub(crate) async fn remove_target_homepage_profile_on(");
requireOrder(profileRetirement, "profile.remove_web_target(target_id)", "self.persist_homepage_profile_on", "target profile removes both types of override before persistence");
const profilePersistence = functionBody(homepageOwner, "pub(crate) async fn persist_homepage_profile_on(");
requireOrder(profilePersistence, "active.update(txn)", "persisted.settings != settings", "homepage profile verifies the persisted settings");
requireOrder(profilePersistence, "persisted.settings != settings", "self.publish_index_refresh", "homepage profile verifies settings before publication");
requirePattern(homepageOwner, /let Some\(target\) = target else \{[\s\S]*?return Ok\(Unassigned\);/, "stale homepage Web target must not inherit");
if (webRoutingOwner.includes("InheritIfMissing")) problems.push("stale Web routing target must not inherit");
requireText(webRoutingOwner, ".ok_or_else(missing)?", "Web routing demands an attached target");
const beginChannelChildWrite = functionBody(service, "async fn begin_channel_child_write(");
requireOrder(
  beginChannelChildWrite, "self.begin_lifecycle_tx(tenant_id)", "Self::load_channel_for_write",
  "target writes share lifecycle admission and revalidate the parent under lock",
);
for (const [name, firstAction] of [
  ["add_target", "clear_primary_target"],
  ["update_target", "Self::load_target_for_write"],
  ["delete_target", "Self::load_target_for_write"],
]) {
  requireOrder(
    childWrites.get(name), ".begin_channel_child_write(tenant_id, channel_id)", firstAction,
    `${name} admits the parent before touching targets`,
  );
}
requireOrder(
  childWrites.get("update_target"),
  "Self::load_target_for_write", "clear_primary_target",
  "promotion locks its candidate before demotion takes the resolution-generation row",
);

const beginRuleWrite = functionBody(service, "async fn begin_policy_rule_write(");
requireOrder(
  beginRuleWrite, "self.begin_lifecycle_tx(tenant_id)", "Self::load_policy_for_write(&txn, tenant_id, policy_set_id)",
  "policy-rule writes recheck the set after taking the shared tenant lifecycle lock",
);
for (const [command, readOrWrite] of [
  ["create_resolution_rule", "Self::ensure_channel_for_tenant_on"],
  ["update_resolution_rule", "Self::load_rule_for_write"],
  ["reorder_resolution_rules", "Self::lock_rule_selection"],
  ["remove_resolution_rule", "Self::load_rule_for_write"],
]) {
  requireOrder(
    functionBody(service, `pub async fn ${command}_for_tenant(`), ".begin_policy_rule_write(tenant_id, policy_set_id)", readOrWrite,
    `${command} admits the transaction before reading or writing rule state`,
  );
}
// The public transport must pass its already admitted namespace. Do not
// rediscover it from a mutable resource ID, including rule sets without children.
for (const path of [CONTROLLER, "crates/modules/rustok-channel/admin/src/transport/native_server_adapter.rs"]) {
  const transport = read(path);
  for (const method of [
    "add_target", "update_target", "delete_target",
    "bind_oauth_app", "revoke_oauth_app_binding",
  ]) {
    requirePattern(transport, new RegExp(`\\.${method}_for_tenant_checked\\(\\s*tenant\\.id,`), `${path} carries admitted scope into ${method}`);
    if (transport.includes(`.${method}_checked(`)) problems.push(`${path} uses unscoped ${method}`);
  }
  for (const legacyWriter of ["bind_module", "remove_module_binding"]) {
    if (transport.includes(`.${legacyWriter}_for_tenant_checked(`) || transport.includes(`.${legacyWriter}_checked(`))
      problems.push(`${path} must not author Channel-level module availability`);
  }
  for (const method of ["create_resolution_rule", "update_resolution_rule", "reorder_resolution_rules", "remove_resolution_rule"]) {
    requirePattern(transport, new RegExp(`\\.${method}_for_tenant\\(\\s*tenant\\.id,`), `${path} carries admitted scope into ${method}`);
    if (transport.includes(`.${method}(`)) problems.push(`${path} uses unscoped ${method}`);
  }
}
const retiredWriter = functionBody(read(CONTROLLER), "async fn retired_channel_module_binding(", "\n}");
requireText(retiredWriter, "StatusCode::GONE", "Retired module bindings must not report mutation success");
requireText(retiredWriter, "ensure_channel_manage_access(tenant.id, &current)?", "Retired route still enforces authenticated Channel scope");
const channelAdminCard = read("crates/modules/rustok-channel/admin/src/ui/leptos/channel_card.rs");
if (/transport::(?:bind_module|delete_module_binding)\(/.test(channelAdminCard))
  problems.push("Channel admin must not manage module availability");
for (const endpoint of ['endpoint = "channel/bind-module"', 'endpoint = "channel/delete-module-binding"']) {
  if (read("crates/modules/rustok-channel/admin/src/transport/native_server_adapter.rs").includes(endpoint))
    problems.push("Native Channel module availability writer must remain retired");
}
for (const body of [beginChannelChildWrite, beginRuleWrite]) {
  if (body.includes("ensure_channel_exists") || body.includes("policy_set_tenant_for_trusted_caller")) problems.push("scoped owner writer must never derive tenant from a resource ID");
}
const patchRule = functionBody(service, "pub async fn update_resolution_rule_for_tenant(");
requireOrder(patchRule, "Self::load_rule_for_write", 'require_rule_field("priority"', "rule edits check the submitted before-value against the locked row");
requirePattern(patchRule, /require_rule_field\(\s*"locale",\s*&locale\.as_deref\(\)\.unwrap_or_default\(\),\s*&edit\.expected\.as_str\(\),\s*\)\?;/,
  "locale predicate compares the exact observed catalog value");
requireOrder(patchRule, '"locale",', "active.update(&txn)", "predicate conflicts reject the whole write before updating the row");
requireText(read("apps/server/src/controllers/channel.rs"), '"channel_policy_rule_field_stale"', "REST reports a distinct conflict for a stale field");
requireText(read("crates/modules/rustok-channel/admin/src/transport/native_server_adapter.rs"), "update_resolution_rule_input(UpdateResolutionRuleRequest", "native admin shares REST rule edit normalization");
const reorderRules = functionBody(service, "pub async fn reorder_resolution_rules_for_tenant(");
requireOrder(reorderRules, "validate_rule_permutation(&input.expected_rule_ids, &input.rule_ids)", ".begin_policy_rule_write(tenant_id, policy_set_id)", "reorder validates both submitted sequences");
requireOrder(reorderRules, "Self::lock_rule_selection", ".eq(input.expected_rule_ids)", "reorder compares the observed order against the locked rules");
requireOrder(reorderRules, "ChannelError::stale_rule_order()", "active.update(&txn)", "reorder rejects a stale read before modifying priorities");
requireOrder(reorderRules, "response.push(", "txn.commit()", "reorder returns the permutation applied by its own transaction");
requireText(read("apps/server/src/controllers/channel.rs"), "expected_rule_ids: input.expected_rule_ids", "REST forwards the observed rule order to the owner");
requireText(read("crates/modules/rustok-channel/admin/src/transport/native_server_adapter.rs"), '.map(|rule_id| parse_uuid(rule_id, "expected_rule_id"))', "native admin parses the observed rule order before sending it to the owner");
const removeRule = functionBody(service, "pub async fn remove_resolution_rule_for_tenant(");
requireText(removeRule, "delete_many()", "remove_resolution_rule deletes by filter, not by model");
requireText(removeRule, "Column::PolicySetId.eq(policy_set_id)", "remove_resolution_rule is policy-set scoped");
requireText(removeRule, "rows_affected == 0", "remove_resolution_rule reports a lost race as NotFound");
if (/\.delete\(&self\.db\)/.test(service)) {
  problems.push("the owner must not use ActiveModel::delete() (it surfaces a lost race as DbErr::RecordNotDeleted -> 500)");
}

const createChannel = functionBody(service, "pub async fn create_channel(");
const createChannelWithNameLocale = functionBody(service, "pub async fn create_channel_with_name_locale(");
requireText(createChannel, "create_channel_with_name_locale(input, None)", "ordinary Channel creates must use the same validated write path");
const updateChannel = functionBody(service, "pub async fn update_channel(");
const updateChannelWithNameEdit = functionBody(service, "pub async fn update_channel_with_name_edit(");
requireText(updateChannel, "update_channel_with_name_edit(tenant_id, channel_id, input, None)", "ordinary Channel updates must use the same validated write path");
requireText(createChannelWithNameLocale, "normalize_channel_settings(", "create_channel must validate the settings shape");
requirePattern(
  updateChannelWithNameEdit,
  /\.map\(normalize_channel_settings\)\s*\.transpose\(\)\?/,
  "update_channel must validate the settings shape",
);

// Target claims: the collision is classified from state, not from index names,
// so a lost race in the primary slot is a retryable conflict, not a false
// "target already exists".
const addTarget = childWrites.get("add_target");
const updateTarget = childWrites.get("update_target");
for (const [name, body] of [
  ["add_target", addTarget],
  ["update_target", updateTarget],
]) {
  if (!body.includes("classify_target_conflict("))
    problems.push(`${name} must classify a target unique violation`);
  if (body.includes("ChannelError::TargetAlreadyExists("))
    problems.push(`${name} must not answer every unique violation as TargetAlreadyExists`);
}
const classifyTarget = functionBody(service, "async fn classify_target_conflict(", "\n}");
for (const field of [
  "Column::TenantId.eq(tenant_id)",
  "Column::TargetType.eq(target_type.as_str())",
  "Column::Value.eq(target_value)",
  "Column::Id.ne(target_id)",
]) {
  requireOrder(classifyTarget, field, "match claim.one(db).await", "target conflict classification queries the exact competing claim");
}
// Web claims are tenant-wide; non-web identities are unique within a channel
// under migration 000018. Both may return duplicate only on an actual claim.
requirePattern(classifyTarget,
  /if target_type != ChannelTargetType::WebDomain \{\s*claim = claim\.filter\(channel_target::Column::ChannelId.eq\(channel_id\)\);\s*\}/,
  "non-web duplicate claims must be channel-scoped");
requirePattern(classifyTarget, /Ok\(Some\(_\)\) => \{\s*ChannelError::TargetAlreadyExists\(/,
  "only an observed competing claim may be reported as duplicate target");
requireText(classifyTarget, "Ok(_) if requested_primary => ChannelError::Conflict(", "unclaimed primary-slot race is retryable");
requireText(classifyTarget, "Ok(_) => ChannelError::Conflict(", "unclaimed target race is retryable");

// Bind upserts and their read-back share one transaction, so a concurrent unbind
// cannot turn a successful bind into a `Database(RecordNotInserted)`.
for (const [name, identity] of [
  ["bind_oauth_app", "Column::OauthAppId.eq(input.oauth_app_id)"],
]) {
  const body = childWrites.get(name);
  requireOrder(body, ".begin_channel_child_write(tenant_id, channel_id)", "exec_without_returning(&txn)",
    `${name} rechecks its channel before the binding upsert`);
  requireOrder(body, "Column::ChannelId.eq(channel_id)", "exec_without_returning(&txn)", `${name} selection is channel-scoped`);
  requireOrder(body, identity, "exec_without_returning(&txn)", `${name} selection is identity-scoped`);
  requireOrder(body, identity, "Self::lock_channel_child_selection(&txn, selection.clone())", `${name} locks the selected binding before comparing it`);
  const afterUpsert = body.slice(body.indexOf("exec_without_returning(&txn)"));
  requirePattern(afterUpsert, /let model = selection\s*\.one\(&txn\)/, `${name} must read the row back from the same transaction`);
  requireOrder(afterUpsert, "let model = selection", "txn.commit().await?;", `${name} must commit the transaction after reading back`);
}

const oauthBind = childWrites.get("bind_oauth_app");
const oauthAppLock = functionBody(service, "async fn lock_active_oauth_app(");
requireOrder(oauthBind, "self.lock_active_oauth_app", "exec_without_returning(&txn)",
  "OAuth binding locks the admitted app before the binding upsert");
const authReferences = read("crates/modules/rustok-auth/src/oauth_reference.rs");
requirePattern(oauthAppLock, /reference\s*\.lock_active_oauth_application\(/, "Channel delegates OAuth admission to the Auth owner");
requireText(authReferences, "id = $1 AND tenant_id = $2 AND is_active = TRUE AND revoked_at IS NULL", "OAuth app admission is active, unrevoked and namespace-scoped");
requireText(oauthAppLock, "ChannelError::OAuthReferenceUnavailable", "OAuth admission fails closed when no Auth participant was selected");
requireText(oauthAppLock, "active.matches(tenant_id, oauth_app_id)", "OAuth admission verifies the selected provider's exact identity");
const parentPin = functionBody(service, "async fn pin_oauth_cascade_parents(");
requireText(parentPin, "verify_pinned_oauth_applications(tenant_id, &app_ids, &pinned)", "OAuth parent pin verifies the exact ordered proof");
const authPortsManifest = read("crates/modules/rustok-auth/ports/Cargo.toml");
if (/^sea-orm(?:-migration)?\s*[.=]/m.test(authPortsManifest))
  problems.push("Auth portable ports must not depend on storage");
const host = read("apps/server/src/services/host_runtime.rs");
requireText(host, "rustok_auth::in_process_oauth_application_read_port", "Host selects the Auth reader");
requireText(host, "rustok_auth::in_process_oauth_application_reference_port", "Host selects the Auth transaction participant");
requireText(host, "host.with_shared_value(read).with_shared_value(reference)", "Host publishes the same selected providers to native SSR");
requireText(authReferences, "FOR SHARE NOWAIT", "OAuth app admission blocks concurrent deactivation without deadlock");
requireText(authReferences, "tenant_id = $1 AND id IN ({binds}) ORDER BY id FOR KEY SHARE NOWAIT", "Auth pins cascade parents in deterministic order");
requireText(service, "rustok_api::storage_namespace::pin_storage_namespace(", "Channel uses the platform namespace contract");
requireText(service, "RuntimeLocale::new(rustok_api::PLATFORM_FALLBACK_LOCALE)", "Detached Channel name authoring uses the platform creation seed");
requireText(service, "fallback.map_or(rustok_api::PLATFORM_FALLBACK_LOCALE, TenantLocale::as_str)", "Channel name display uses a host projection or the neutral presentation seed");
if (service.includes("read_namespace_default_locale_on") || service.includes("tenant_default_locale("))
  problems.push("Channel name inventory must not consult Tenant language storage");
const nativeAdmin = read("crates/modules/rustok-channel/admin/src/transport/native_server_adapter.rs");
for (const source of [service.split("#[cfg(test)]")[0], nativeAdmin]) {
  if (/\b(?:FROM|JOIN)\s+(?:tenants|oauth_apps|oauth_app_translations)\b/i.test(source))
    problems.push("Channel runtime must not directly query private namespace or Auth tables");
}
requirePattern(nativeAdmin, /oauth_reader\s*\.read_active_oauth_application_options\(/, "Native admin uses Auth directory");
requirePattern(nativeAdmin, /directory\s*\.verify_scope\(tenant\.id\)/, "Native admin verifies the selected OAuth directory scope");
const channelManifest = read("crates/modules/rustok-channel/Cargo.toml");
const channelTranslation = read("crates/modules/rustok-channel/src/translation_target.rs");
if (/^rustok-(?:tenant|outbox|events-module)\s*[.=]/m.test(channelManifest))
  problems.push("Channel must not require the Tenant engine, Events owner runtime, or Outbox runtime");
requireText(channelManifest, "rustok-outbox-storage.workspace = true", "Channel selects the shared receipt primitive (2026-08-03 ADR)");
requireText(channelTranslation, "rustok_outbox_storage::idempotency", "Channel receipts use the canonical storage contract without Events runtime");
if (/rustok_outbox_storage::(?!idempotency\b)|rustok_events_module/.test(channelTranslation))
  problems.push("Channel translations may use the receipt primitive, not a concrete event transport");
requireOrder(channelTranslation, "idempotency::lock_current(&txn, lease)", "ChannelService::load_channel_for_write", "Channel fences receipts before aggregate locks");
requireOrder(channelTranslation, "txn.rollback().await.map_err(database)?", "idempotency::release_retryable", "Channel releases a receipt only after known rollback");
requirePattern(read(CONTROLLER), /oauth_reader\s*\.read_active_oauth_application_options\(/, "REST admin uses Auth directory");
requirePattern(read(CONTROLLER), /directory\s*\.verify_scope\(tenant\.id\)/, "REST admin verifies the selected OAuth directory scope");
for (const name of ["revoke_oauth_app_binding"]) {
  const body = childWrites.get(name);
  requireOrder(body, ".begin_channel_child_write(tenant_id, channel_id)", "Self::lock_channel_child_selection", `${name} rechecks the channel and locks the response row`);
  requireOrder(body, "Self::lock_channel_child_selection", ".exec(&txn)", `${name} locks the response before deleting`);
  requireOrder(body, ".exec(&txn)", "txn.commit()", `${name} deletes through the transaction that observed the row`);
}

// ---------------------------------------------------------------------------
// Retired column: nothing outside the migrations reads or writes it.
// ---------------------------------------------------------------------------
const entityChannel = read(ENTITY_CHANNEL);
const entityTarget = read(ENTITY_TARGET);
if (/pub\s+status\s*:/.test(entityChannel))
  problems.push("the channels entity must not declare a status column: the publication state is derived from is_active");
requireText(entityTarget, "pub tenant_id: Uuid,", "channel_targets entity exposes the denormalized tenant_id");

const skippedDirectories = new Set(["target", "node_modules", ".git", "dist", "build"]);
const scan = (root) => {
  const found = [];
  const walk = (directory) => {
    let entries;
    try {
      entries = readdirSync(directory, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      const absolute = path.join(directory, entry.name);
      if (entry.isDirectory()) {
        if (!skippedDirectories.has(entry.name)) walk(absolute);
        continue;
      }
      if (!entry.name.endsWith(".rs")) continue;
      const relative = path.relative(repoRoot, absolute).split(path.sep).join("/");
      if (relative.includes("/src/migrations/") || relative.includes("/migrations/")) continue;
      found.push({ relative, source: readFileSync(absolute, "utf8") });
    }
  };
  for (const directory of ["crates", "apps"]) walk(path.join(repoRoot, directory));
  return found;
};

for (const file of scan(repoRoot)) {
  if (/\bchannels\.status\b/i.test(file.source)) {
    problems.push(`${file.relative}: reads or writes the retired channels.status column`);
  }
  if (/channel::Column::Status/.test(file.source)) {
    problems.push(`${file.relative}: references a status column on the channel entity`);
  }
}

// The commerce storefront read path must not turn the owner's typed conflict
// into a `500` (and must not claim `409` on a `GET`).
const commerceStore = read(COMMERCE_STORE);
const storefrontChannelMapper = functionBody(
  commerceStore,
  "fn map_storefront_channel_error(",
);
requireText(
  storefrontChannelMapper,
  "PortErrorKind::Conflict =>",
  "the commerce storefront must map the typed channel conflict explicitly",
);
requireText(
  storefrontChannelMapper,
  "commerce_store_channel_conflict",
  "the commerce storefront must answer a retryable conflict code",
);
requirePattern(
  storefrontChannelMapper,
  /PortErrorKind::Conflict => \(\s*StatusCode::SERVICE_UNAVAILABLE/,
  "a channel conflict on a storefront read is a retry, not a 500 or a 409",
);
// ---------------------------------------------------------------------------
// Runtime proof: the SQLite suite that must actually execute these invariants.
// ---------------------------------------------------------------------------
const lifecycleTest = read(
  "crates/modules/rustok-channel/tests/lifecycle_invariants_sqlite.rs",
);
for (const caseName of [
  "only_one_default_channel_per_tenant",
  "only_one_active_policy_set_per_tenant",
  "rejected_active_policy_creation_preserves_the_active_set_and_retry_is_a_noop",
  "deactivating_the_default_promotes_the_oldest_active_channel",
  "deactivating_the_last_active_channel_clears_the_default",
  "deleting_the_default_promotes_the_oldest_active_channel",
  "a_web_host_can_only_be_claimed_once_per_tenant",
  "the_same_web_host_is_allowed_in_another_tenant",
  "adding_a_second_primary_target_demotes_the_previous_one",
  "rejected_primary_target_update_keeps_the_old_primary_and_host",
  "channel_settings_must_be_a_json_object",
  "removing_a_resolution_rule_twice_answers_not_found",
]) {
  requireText(lifecycleTest, `async fn ${caseName}(`, "sqlite lifecycle suite");
}

// The PostgreSQL-only half of 000013 (`SET NOT NULL`, the composite FK, the
// symmetric `down()`) cannot run on SQLite, so it has its own ignored suite.
const postgresTest = read(
  "crates/modules/rustok-channel/tests/lifecycle_invariants_postgres.rs",
);
requireText(
  postgresTest,
  '#[ignore = "requires a disposable PostgreSQL database',
  "postgres suite must be opt-in for a disposable server",
);
requireText(
  postgresTest,
  "for migration in rustok_channel::migrations::migrations()",
  "postgres suite must apply the real migrations",
);
if ((postgresTest.match(/with_postgres_database\(&admin_url, &name,/g) ?? []).length !== 5) {
  throw new Error("all five Channel PostgreSQL scopes must use exclusive fixture ownership");
}
for (const forbidden of ["create_postgres_database(", "drop_postgres_database_if_exists(", "tokio::spawn("]) {
  if (postgresTest.includes(forbidden)) throw new Error(`Channel PostgreSQL fixture bypass: ${forbidden}`);
}
requireText(postgresTest, "tokio::task::JoinSet::new()", "lock contenders are aborted when their fixture worker is cancelled");
requireText(postgresTest, "fixture_tasks_abort_when_owner_is_dropped", "fixture task cancellation must be exercised");
const identityPostgres = read("crates/modules/rustok-channel/tests/index_identity_postgres.rs");
for (const required of ["with_postgres_database(&admin_url, &name,", "fixture.connection()", "fixture.spawn_child(&mut command)", "child.try_wait().await?"]) {
  requireText(identityPostgres, required, "standalone Channel database and direct child ownership");
}
for (const forbidden of ["create_postgres_database(", "drop_postgres_database_if_exists(", ".spawn()?", "child.kill()"]) {
  if (identityPostgres.includes(forbidden)) throw new Error(`standalone Channel fixture bypass: ${forbidden}`);
}
requireText(postgresTest, "verify_up_invariants(", "postgres suite must assert the up() invariants");
requireText(postgresTest, "verify_policy_activation_locks_before_generation(&db, false)", "postgres suite covers lock ordering during policy activation");
requireText(postgresTest, "verify_policy_activation_locks_before_generation(&db, true)", "postgres suite covers lock ordering during active policy creation");
requireText(postgresTest, "verify_policy_rename_takes_generation_before_translation_clock(&db)", "postgres suite covers the policy rename journal lock order");
requireText(postgresTest, "verify_policy_rule_write_order(&db).await?", "postgres suite exercises concurrent rule patches and reorder racing a channel cascade");
requireText(postgresTest, "verify_primary_target_write_order(&db).await?", "postgres suite exercises target promotion racing another edit");
requireText(postgresTest, "verify_child_write_after_parent_delete(&db, false)", "postgres suite exercises target admission after a cascading delete");
requireText(postgresTest, "verify_child_write_after_parent_delete(&db, true)", "postgres suite exercises module binding admission after a cascading delete");
requireText(postgresTest, "verify_oauth_bind_rechecks_app_after_deactivation(&db)", "postgres suite exercises OAuth binding admission after app deactivation");
requireText(service, "async fn oauth_binding_requires_an_active_app_of_the_same_tenant(", "SQLite owner test covers OAuth binding admission and role bounds");
requireText(
  postgresTest,
  "channel_targets.tenant_id must be NOT NULL",
  "postgres suite must prove the denormalized tenant column is NOT NULL",
);
requireText(
  postgresTest,
  '"fk_channel_targets_tenant_channel"',
  "postgres suite must prove the composite tenant/channel FK",
);
requireText(
  postgresTest,
  "verify_down_restores_the_retired_column(",
  "postgres suite must prove down() is symmetric",
);

// ---------------------------------------------------------------------------
// Transport mapping of the typed conflict.
// ---------------------------------------------------------------------------
requireText(read(ERROR), "Conflict(String)", "ChannelError carries a typed conflict");
const ports = read(PORTS);
requireText(ports, "crate::ChannelError::Conflict(message) =>", "ports map the conflict");
requireText(ports, "PortErrorKind::Conflict", "ports use PortErrorKind::Conflict");
const controller = read(CONTROLLER);
requireText(controller, "ChannelError::Conflict(_) =>", "REST maps the conflict");
requireText(controller, "StatusCode::CONFLICT", "REST answers 409");
if (!oauthAppLock.includes("ChannelError::NotFound(oauth_app_id)") ||
    !controller.includes("ChannelError::NotFound(_) => Error::NotFound"))
  problems.push("a foreign OAuth app must answer 404, like a foreign channel or policy set");
if (/Error::BadRequest\(\s*"OAuth app/.test(controller))
  problems.push("a foreign OAuth app must not answer 400: the status code would disclose that the app exists in another tenant");

if (problems.length > 0) {
  for (const problem of problems) {
    console.error(`[verify-channel-lifecycle-invariants] ${problem}`);
  }
  process.exit(1);
}

console.log("[verify-channel-lifecycle-invariants] OK");
