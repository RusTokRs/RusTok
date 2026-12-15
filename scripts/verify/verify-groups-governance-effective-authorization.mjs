import fs from "node:fs";
import path from "node:path";
import { maskRustNonCode } from "./native-module-layout.mjs";

const root = process.env.RUSTOK_VERIFY_REPO_ROOT || process.cwd();
const read = (relative) => fs.readFileSync(path.join(root, relative), "utf8");
const governance = read("crates/modules/rustok-groups/src/governance.rs");
const transaction = read("crates/modules/rustok-groups/src/membership_enforcement_transaction.rs");
const graphql = read("crates/modules/rustok-groups/src/graphql_governance.rs");
const registry = JSON.parse(read("crates/modules/rustok-groups/contracts/groups-fba-registry.json"));
const plan = read("crates/modules/rustok-groups/docs/implementation-plan.md");

function requireText(source, needle, message) {
  if (!source.includes(needle)) throw new Error(message);
}

for (const marker of [
  "lock_group(&transaction",
  "reserve_group_write_for_update",
  "replay_receipt::<GroupGovernanceResult>",
  "receipt.group_id != group_id",
  "receipt.actor_user_id != actor_user_id",
  "lock_governance_memberships",
  "lock_ownership_memberships",
  "resolve_group_membership_enforcement",
  "GroupMembershipEffectiveStatus::Suspended",
  "GroupMembershipEffectiveStatus::LegacyBanned",
  "effective_manager_role",
  "effective_governance_role",
  "validate_platform_recovery_owner_state",
  "current group owner effective membership is not recoverable",
  "validate_owner_identity",
  "effective_local_manager",
  "effective_current_owner",
]) {
  requireText(governance, marker, `Groups governance source is missing ${marker}`);
}

// Governance now locks both row sets in bounded, tenant-scoped batches.
const lockSet = /^async fn lock_membership_set\([\s\S]*?^\}/m
  .exec(maskRustNonCode(governance))?.[0]?.replace(/\s/g, "");
if (!lockSet) throw new Error("Groups governance is missing its lock_membership_set implementation");

function requireInOrder(source, markers, label) {
  let offset = 0;
  for (const marker of markers) {
    const index = source.indexOf(marker, offset);
    if (index === -1) throw new Error(`${label}: missing or out of order ${marker}`);
    offset = index + marker.length;
  }
}

const lockClause = "iftransaction.get_database_backend()!=DatabaseBackend::Sqlite{query=query.lock_exclusive();}";
requireInOrder(lockSet, [
  "user_ids.sort_unstable();",
  "user_ids.dedup();",
  "membership::Entity::find()",
  ".filter(membership::Column::TenantId.eq(tenant_id))",
  ".filter(membership::Column::GroupId.eq(group_id))",
  ".filter(membership::Column::UserId.is_in(user_ids))",
  ".order_by_asc(membership::Column::UserId)",
  lockClause,
  "query.all(transaction).await?",
  "letmutmembership_ids=memberships.iter().map(|row|row.id).collect::<Vec<_>>();",
  "membership_ids.sort_unstable();",
  "if!membership_ids.is_empty(){",
  "membership_enforcement::Entity::find()",
  ".filter(membership_enforcement::Column::TenantId.eq(tenant_id))",
  ".filter(membership_enforcement::Column::MembershipId.is_in(membership_ids))",
  ".order_by_asc(membership_enforcement::Column::MembershipId)",
  lockClause,
  "query.all(transaction).await?",
], "Groups governance membership/enforcement lock sequence");

for (const forbidden of [
  "async fn find_membership(",
  "fn active_role(",
  "replay_receipt::<GroupGovernanceResult>(\n            &transaction,\n            tenant_id,\n            &idempotency_key",
]) {
  if (governance.includes(forbidden)) {
    throw new Error(`Groups governance retains a pre-cutover shortcut: ${forbidden}`);
  }
}

for (const marker of [
  "reserve_group_write_for_update",
  "UPDATE groups SET version = version WHERE tenant_id = ? AND id = ?",
  "lock_exclusive()",
]) {
  requireText(transaction, marker, `Shared Groups writer reservation is missing ${marker}`);
}

for (const marker of [
  "GroupGovernanceCommandPort::change_group_role",
  "GroupGovernanceCommandPort::transfer_group_ownership",
  "PortActor::user",
  "with_claim(permission.to_string())",
]) {
  requireText(graphql, marker, `Groups governance GraphQL transport is missing ${marker}`);
}

const port = registry?.provider?.ports?.find((item) => item?.name === "GroupGovernanceCommandPort");
if (!port) throw new Error("Groups FBA registry is missing GroupGovernanceCommandPort");
if (port.authorization !== "effective_owner_admin_hierarchy_or_platform_manage") {
  throw new Error("Groups governance must publish effective owner/admin authorization");
}
if (port.receipt_replay_order !== "after_group_serialization_before_current_effective_authorization") {
  throw new Error("Groups governance receipt replay order is not locked");
}
if (port.receipt_identity !== "tenant_group_actor_command_request_hash") {
  throw new Error("Groups governance receipt identity is not actor/group bound");
}
if (port.lock_order !== "group_then_memberships_uuid_order_then_enforcements_membership_id_order") {
  throw new Error("Groups governance lock order is not deterministic");
}
if (port.new_owner_effective_state !== "active_required") {
  throw new Error("Groups ownership transfer must require an effective-active new owner");
}
if (registry?.governance?.effective_authorization !== "implemented_source") {
  throw new Error("Groups governance effective authorization is not source-complete in registry");
}
if (registry?.governance?.platform_owner_recovery !== "may_transfer_away_from_suspended_current_owner") {
  throw new Error("Groups governance platform recovery contract is not locked");
}
if (registry?.evidence?.governance_transport_parity !== null || registry?.evidence?.governance_concurrency !== null) {
  throw new Error("Unexecuted governance runtime evidence must remain null");
}

for (const marker of [
  "Source-complete governance effective authorization",
  "tenant + group + actor + command + request hash",
  "effective-active new owner",
  "suspended current owner",
  "Corrupt enforcement row",
  "verify-groups-governance-effective-authorization.mjs",
  "governance concurrency",
]) {
  requireText(plan, marker, `Canonical Groups plan is missing ${marker}`);
}

console.log("Groups governance effective authorization source guard passed");
