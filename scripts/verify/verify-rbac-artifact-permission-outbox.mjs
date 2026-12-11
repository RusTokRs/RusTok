#!/usr/bin/env node
// RBAC artifact permission owner-event and transactional-outbox guardrails.

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

function read(relativePath) {
  const absolutePath = path.join(repoRoot, relativePath);
  if (!existsSync(absolutePath)) {
    failures.push(`${relativePath}: expected file`);
    return "";
  }
  return readFileSync(absolutePath, "utf8");
}

function requireMarker(text, marker, description) {
  const found = typeof marker === "string" ? text.includes(marker) : marker.test(text);
  if (!found) failures.push(description);
}

function forbidMarker(text, marker, description) {
  const found = typeof marker === "string" ? text.includes(marker) : marker.test(text);
  if (found) failures.push(description);
}

function between(text, start, end) {
  const startIndex = text.indexOf(start);
  if (startIndex < 0) return "";
  const endIndex = text.indexOf(end, startIndex + start.length);
  return endIndex < 0 ? text.slice(startIndex) : text.slice(startIndex, endIndex);
}

const paths = {
  modules: "modules.toml",
  modulesExample: "modules.toml.example",
  moduleManifest: "crates/modules/rustok-rbac/rustok-module.toml",
  cargo: "crates/modules/rustok-rbac/Cargo.toml",
  event: "crates/libs/rustok-events/src/rbac_artifact_permission.rs",
  eventLib: "crates/libs/rustok-events/src/lib.rs",
  contract: "crates/libs/rustok-events/src/contract.rs",
  rbacLib: "crates/modules/rustok-rbac/src/lib.rs",
  rbacModule: "crates/modules/rustok-rbac/src/module.rs",
  owner: "crates/modules/rustok-rbac/src/artifact_permission_assignment.rs",
  host: "apps/server/src/controllers/artifact_permissions.rs",
  integrationTest: "crates/modules/rustok-rbac/tests/artifact_permission_outbox_sqlite.rs",
};

const content = Object.fromEntries(
  Object.entries(paths).map(([name, relativePath]) => [name, read(relativePath)]),
);

const manifestMarker =
  'rbac = { crate = "rustok-rbac", source = "path", path = "crates/modules/rustok-rbac", required = true }';
requireMarker(content.modules, manifestMarker, `${paths.modules}: RBAC Core module must use the host-selected publisher`);
requireMarker(content.modulesExample, manifestMarker, `${paths.modulesExample}: example topology must mirror the RBAC module`);
forbidMarker(content.moduleManifest, 'outbox = { version_req = ">=0.1.0" }', `${paths.moduleManifest}: RBAC owner must receive delivery through its publisher port`);
forbidMarker(content.cargo, "rustok-outbox.workspace = true", `${paths.cargo}: RBAC owner must depend on its publisher port, not the concrete Outbox crate`);

for (const marker of [
  "pub enum RbacArtifactPermissionEvent",
  "AssignmentChanged",
  "artifact_permission_id: Uuid",
  'event_type: "rbac.artifact_role_permission.assignment_changed"',
  "impl sealed::Sealed for RbacArtifactPermissionEvent",
  "impl EventContract for RbacArtifactPermissionEvent",
  "impl ValidateEvent for RbacArtifactPermissionEvent",
  'validate_not_nil_uuid("operation_id", operation_id)',
  'validate_not_nil_uuid("artifact_permission_id", artifact_permission_id)',
  "validate_max_length(",
]) requireMarker(content.event, marker, `${paths.event}: event contract missing ${marker}`);

for (const marker of [
  "mod rbac_artifact_permission;",
  "RBAC_ARTIFACT_PERMISSION_EVENT_SCHEMAS",
  "rbac_artifact_permission_event_schema",
  ".chain(RBAC_ARTIFACT_PERMISSION_EVENT_SCHEMAS.iter())",
]) requireMarker(content.eventLib, marker, `${paths.eventLib}: registry missing ${marker}`);

for (const marker of [
  "RbacArtifactPermission(RbacArtifactPermissionEvent)",
  "Self::RbacArtifactPermission(event) => event.event_type()",
  "Self::RbacArtifactPermission(event) => event.schema_version()",
  "Self::RbacArtifactPermission(event) => event.validate()",
]) requireMarker(content.contract, marker, `${paths.contract}: sealed payload missing ${marker}`);

for (const marker of [
  "ArtifactPermissionAssignmentScope",
  "ArtifactPermissionEventPublisher",
]) requireMarker(content.rbacLib, marker, `${paths.rbacLib}: runtime contract missing ${marker}`);

forbidMarker(content.rbacModule, '&["outbox"]', `\${paths.rbacModule}: RBAC runtime must use the host-selected publisher`);

for (const marker of [
  "pub enum ArtifactPermissionAssignmentScope",
  "Platform",
  "Tenant",
  "pub scope: ArtifactPermissionAssignmentScope",
  "pub installation_id: Uuid",
  "pub permission_key: String",
  "pub trait ArtifactPermissionEventPublisher",
  "transaction: &DatabaseTransaction",
  "event_publisher: Arc<dyn ArtifactPermissionEventPublisher>",
  "validate_permission_key(&command.permission_key)?",
  "scope_key(command.scope, command.tenant_id)",
  "WHERE scope_key = {scope_key} AND installation_id = {installation_id} AND permission_key = {permission_key}",
  "resolve_artifact_permission_identity(transaction, &command).await?",
  "insert_operation(transaction, &artifact_permission, &command)",
  "grant_permission(transaction, &artifact_permission, &command)",
  "assignment_event(operation_id, &artifact_permission, &command)",
  "artifact_permission_id: artifact_permission.id",
  "permission_scope_key",
  "reserve_assignment_state_write(transaction).await?",
  "let changed = previously_granted != command.granted",
  "artifact grant mutation did not establish the requested state",
  "if changed",
  "flush_artifact_grant_invalidation_generation(",
  ".publish_assignment_changed(",
  "transaction.rollback().await.map_err(database_error)?",
  "transaction.commit().await.map_err(database_error)?",
]) requireMarker(content.owner, marker, `${paths.owner}: transactional explicit-scope owner path missing ${marker}`);
for (const forbidden of [
  "rustok_outbox",
  "ORDER BY CASE WHEN scope_key",
  "WHERE id = {artifact_permission_id}",
  "pub artifact_permission_id: Uuid",
]) forbidMarker(content.owner, forbidden, `${paths.owner}: obsolete or hidden-identity path returned: ${forbidden}`);

const wrapper = between(content.owner, "pub async fn assign(", "pub async fn assign_in_transaction(");
const delegated = wrapper.indexOf("self.assign_in_transaction(&transaction, command).await");
const commitIndex = wrapper.indexOf("transaction.commit().await.map_err(database_error)?");
const rollbackIndex = wrapper.indexOf("transaction.rollback().await.map_err(database_error)?");
const priorState = /let previously_granted =\s*assignment_state_on\(transaction, &artifact_permission, &command\)\.await\?/.exec(content.owner);
const changedIndex = content.owner.indexOf("if changed");
const verifiedIndex = content.owner.indexOf("artifact grant mutation did not establish the requested state", changedIndex);
const flushIndex = content.owner.indexOf("flush_artifact_grant_invalidation_generation(", changedIndex);
const publishIndex = content.owner.indexOf(".publish_assignment_changed(", changedIndex);
if (!(delegated >= 0 && commitIndex > delegated && rollbackIndex > delegated &&
      priorState && changedIndex > priorState.index &&
      verifiedIndex > changedIndex && flushIndex > verifiedIndex && publishIndex > flushIndex)) {
  failures.push(`${paths.owner}: expected state change -> generation flush -> publisher port, with owner commit or rollback in the transaction wrapper`);
}
const existingIndex = content.owner.indexOf("if let Some(existing) = find_operation");
if (!(existingIndex >= 0 && existingIndex < publishIndex)) {
  failures.push(`${paths.owner}: exact retry lookup must precede event publication`);
}

const requestBlock = between(
  content.host,
  "pub(crate) struct ArtifactRolePermissionAssignmentRequest {",
  "pub(crate) struct ArtifactRolePermissionAssignmentResponse",
);
for (const marker of [
  "pub scope: ArtifactPermissionAssignmentScopeRequest",
  "pub installation_id: Uuid",
  "pub permission_key: String",
  "pub idempotency_key: String",
]) requireMarker(requestBlock, marker, `${paths.host}: request must carry ${marker}`);
forbidMarker(requestBlock, "artifact_permission_id", `${paths.host}: transport must not require an internal definition UUID`);
for (const marker of [
  "pub(crate) enum ArtifactPermissionAssignmentScopeRequest",
  "ArtifactPermissionAssignmentScopeRequest::Platform => Self::Platform",
  "ArtifactPermissionAssignmentScopeRequest::Tenant => Self::Tenant",
  "scope: input.scope.into()",
  "installation_id: input.installation_id",
  "permission_key: input.permission_key",
  "TransactionalArtifactPermissionEventPublisher",
  ".publish_contract_in_tx(",
  "transactional_event_bus_from_context",
  "request_scope_maps_without_accepting_a_tenant_identifier",
]) requireMarker(content.host, marker, `${paths.host}: host explicit-scope adapter missing ${marker}`);

for (const marker of [
  "ArtifactPermissionAssignmentScope",
  "explicit_scope_mutation_does_not_shadow_platform_or_tenant_definition",
  "grant explicit permission scope",
  "revoke explicit platform scope",
  "revoke explicit tenant scope",
  "assert_eq!(remaining_id, tenant_permission_id)",
  "assert_ne!(remaining_id, platform_permission_id)",
  "assert_eq!(event_grants(&db).await, vec![true, true, false, false])",
  "assert_eq!(event_permission_id, artifact_permission_id)",
  "publication_failure_rolls_back_grant_and_idempotency_receipt",
  'table_count(&db, "rbac_artifact_role_permissions")',
  'table_count(&db, "rbac_artifact_role_permission_operations")',
  'table_count(&db, "rbac_artifact_permission_events")',
]) requireMarker(content.integrationTest, marker, `${paths.integrationTest}: executable explicit-scope owner regression missing ${marker}`);
forbidMarker(content.integrationTest, "rustok_outbox", `${paths.integrationTest}: owner regression must remain transport-neutral`);

if (failures.length > 0) {
  console.error("RBAC artifact permission outbox verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("RBAC artifact permission outbox verification passed");
