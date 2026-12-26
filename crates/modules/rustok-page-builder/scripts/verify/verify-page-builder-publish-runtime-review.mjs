#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const repoRoot = path.resolve(path.dirname(__filename), "..", "..", "..", "..", "..");
const read = (relativePath) =>
  fs.readFileSync(path.join(repoRoot, relativePath), "utf8");

const contract = JSON.parse(
  read("crates/modules/rustok-page-builder/contracts/page-builder-publish-runtime-review.json"),
);
const registry = JSON.parse(
  read("crates/modules/rustok-page-builder/contracts/page-builder-fba-registry.json"),
);
const provider = read(contract.provider.source);
const sanitizer = read(contract.provider.sanitization.source);
const sanitizerEnvelope = read(contract.provider.sanitization.envelope_source);
const publishPolicy = read(contract.provider.sanitization.policy.source);
const policyContract = read(contract.provider.sanitization.policy.contract_source);
const staticLanding = read(contract.provider.sanitization.exact_materialized_recheck_source);
const portsLib = read("crates/modules/rustok-page-builder/ports/src/lib.rs");
const providerLib = read("crates/modules/rustok-page-builder/src/lib.rs");
const pages = read(contract.pages_consumer.source);
const pagesDto = read(contract.pages_consumer.dto_source);
const pagesErrors = read(contract.pages_consumer.error_source);
const pagesModule = read("crates/modules/rustok-pages/src/services/page/mod.rs");
const pagesServices = read("crates/modules/rustok-pages/src/services/mod.rs");
const pagesLib = read("crates/modules/rustok-pages/src/lib.rs");
const receiptEntity = read(contract.pages_consumer.receipt.entity_source);
const receiptMigration = read(contract.pages_consumer.receipt.migration);
const pagesMigrations = read("crates/modules/rustok-pages/src/migrations/mod.rs");
const pagesEntities = read("crates/modules/rustok-pages/src/entities/mod.rs");
const artifactStore = read("crates/modules/rustok-pages/src/services/page_builder_artifact.rs");
const artifactEntity = read(
  "crates/modules/rustok-pages/src/entities/page_static_landing_artifact.rs",
);

function fail(message) {
  console.error(`[verify-page-builder-publish-runtime-review] ${message}`);
  process.exit(1);
}

function requireMarker(source, marker, label) {
  if (!source.includes(marker)) fail(`${label} is missing ${marker}`);
}

function forbidMarker(source, marker, label) {
  if (source.includes(marker)) fail(`${label} still contains ${marker}`);
}

function requireOrderedMarkers(source, markers, label) {
  let previous = -1;
  for (const marker of markers) {
    const index = source.indexOf(marker, previous + 1);
    if (index < 0) fail(`${label} is missing or out of order at ${marker}`);
    previous = index;
  }
}

function sliceBetween(source, start, end, label) {
  const startIndex = source.indexOf(start);
  if (startIndex < 0) fail(`${label} is missing ${start}`);
  const endIndex = source.indexOf(end, startIndex + start.length);
  if (endIndex < 0) fail(`${label} is missing ${end}`);
  return source.slice(startIndex, endIndex);
}

const native = registry.provider.native_computation_contracts;
if (!native || native.profile !== "trusted_embedded_build_only" ||
    native.remote_selection_supported !== false || native.authorization !== "caller_owner" ||
    native.static_landing.immutable_reads_require_engine !== false ||
    native.static_landing.source_admission !== "native_full_revalidation" ||
    native.forum_layout.projection_is_admission !== false ||
    native.forum_layout.requires_live_provider !== false) {
  fail("native computations must not be promoted to remote selection or publication authority");
}
for (const binding of [native.document_render, native.static_landing, native.scenario_release]) {
  requireMarker(read(binding.contract_source), `pub trait ${binding.port}`, "native computation contract");
  requireMarker(read(binding.implementation_source), `impl ${binding.port} for ${binding.implementation}`, "native computation implementation");
}
const staticPort = read(native.static_landing.contract_source);
for (const operation of ["sanitize_static_landing_project", "verify_sanitized_static_landing_project", "compile_materialized_static_landing"]) {
  requireMarker(staticPort, `fn ${operation}(`, "static landing operation contract");
  requireMarker(staticLanding, `fn ${operation}(`, "canonical native static engine");
  requireMarker(pages, `.${operation}(`, "reviewed publish native computation");
}
requireMarker(artifactStore, "rustok_page_builder_ports::landing_artifact", "portable immutable artifact verification");
forbidMarker(artifactStore, "PageBuilderStaticLandingEngine", "immutable artifact reader");
requireMarker(pages, "self.builder_computations.static_landing()?", "reviewed publish consumes selected static engine");
forbidMarker(pages, "use rustok_page_builder::static_landing::PageBuilderStaticLandingEngine", "reviewed publish has no native root construction");
const publishManifest = read(native.static_landing.publish_receipt_participant_source);
requireMarker(publishManifest, "engine: &dyn PageBuilderStaticLandingPort", "transactional provenance uses the selected engine");
requireOrderedMarkers(publishManifest, [
  "verify_publish_manifest_aggregates(&rows, &operation)?",
  "page_publish_operation::Entity::insert(",
  ".exec_without_returning(db)",
  "page_publish_operation_artifact::ActiveModel",
  "page_publish_rebuild_source::ActiveModel",
], "prepared aggregate verification before explicit receipt/manifest writes");
forbidMarker(publishManifest, "rustok_page_builder::", "provenance participant has no native root construction");

requireMarker(read(native.scenario_release.binding_source), "extensions.insert(evaluator)", "registered native scenario evaluator");
requireMarker(read(native.static_landing.binding_source), "extensions.insert(static_engine)", "registered static engine");
requireMarker(read(native.document_render.binding_source), "extensions.insert(renderer)", "registered document renderer");
requireMarker(read(native.static_landing.consumer_selection_source), "Option<Arc<dyn PageBuilderStaticLandingPort>>", "explicit static engine withholding");
requireMarker(read(native.document_render.consumer_selection_source), "Option<Arc<dyn PageBuilderDocumentRenderingPort>>", "explicit renderer withholding");
requireMarker(read(native.scenario_release.consumer_selection_source), "host.shared_get::<Option<SelectedScenarioRelease>>()", "explicit scenario withdrawal selection");
requireMarker(pages, "self.scenario_release.as_deref()", "reviewed publish uses host-selected evaluator");
forbidMarker(pages, "PageBuilderRuntimeScenarioReleaseInspector", "reviewed publish does not construct a provider");
requireMarker(read(native.forum_layout.implementation_source), "inspect_forum_workspace_slots(markup)", "actual Forum markup inspection");
requireMarker(read(native.forum_layout.implementation_source), "inspection.plan.validate_surface(surface)", "shared Forum placement check");

if (contract.status !== "atomic_service_ready") {
  fail(`unexpected contract status: ${contract.status}`);
}
if (
  contract.provider.context.persisted !== false ||
  contract.provider.sanitization.raw_context_persisted !== false ||
  contract.pages_consumer.raw_context_persisted !== false
) {
  fail("reviewed runtime context must remain transient");
}
if (
  contract.provider.review_hash.algorithm !== "sha256" ||
  contract.provider.sanitization.hash_algorithm !== "sha256" ||
  contract.provider.sanitization.policy.hash_algorithm !== "sha256" ||
  contract.pages_consumer.receipt.hash_algorithm !== "sha256"
) {
  fail("review, policy, sanitization and receipt identities must use sha256");
}
// Runtime constants own the format identities; contract JSON is a projection.
const sanitizationFormat = sanitizerEnvelope.match(
  /pub const PAGE_BUILDER_STATIC_SANITIZATION_FORMAT:\s*&str\s*=\s*"([^"]+)";/,
)?.[1];
const policyFormat = policyContract.match(
  /pub const PAGE_BUILDER_STATIC_PUBLISH_POLICY_FORMAT:\s*&str\s*=\s*"([^"]+)";/,
)?.[1];
const registrySanitization = registry.provider.static_sanitization_contract;
const pagesPublish = registry.consumers.find(
  (consumer) => consumer.module_slug === "pages",
)?.atomic_publish;
if (
  !sanitizationFormat ||
  !policyFormat ||
  contract.provider.sanitization.format !== sanitizationFormat ||
  contract.provider.sanitization.policy.format !== policyFormat ||
  registrySanitization?.format !== sanitizationFormat ||
  registrySanitization?.policy?.format !== policyFormat ||
  registrySanitization?.envelope_source !== contract.provider.sanitization.envelope_source ||
  registrySanitization?.policy?.contract_source !== contract.provider.sanitization.policy.contract_source ||
  pagesPublish?.sanitization_format !== sanitizationFormat ||
  pagesPublish?.policy_format !== policyFormat
) {
  fail("static publish sanitization/policy formats disagree with runtime constants");
}
if (
  JSON.stringify(contract.provider.sanitization.hash_payload) !==
  JSON.stringify([
    "format",
    "policy_format",
    "policy_hash",
    "sanitized_project",
  ])
) {
  fail("sanitization hash must bind policy evidence and the exact sanitized project");
}
if (
  contract.provider.sanitization.policy.enforcement.pre_materialization !== true ||
  contract.provider.sanitization.policy.enforcement.exact_materialized_document !== true ||
  contract.provider.sanitization.policy.failure_mode !== "reject_not_drop"
) {
  fail("static publish policy must fail closed before and after materialization");
}

for (const marker of [
  `pub struct ${contract.provider.dto}`,
  `pub enum ${contract.provider.error}`,
  "pub fn validate(&self)",
  "pub fn preview_runtime(",
  "pub fn runtime_context_hash(",
  "ReviewHashMismatch",
]) {
  requireMarker(provider, marker, "reviewed runtime provider");
}
requireMarker(portsLib, "pub mod publish_runtime;", "provider runtime export");
requireMarker(portsLib, contract.provider.dto, "provider runtime export");

for (const marker of [
  `pub(crate) fn ${contract.provider.sanitization.function}`,
  "StaticLandingCompiler::default().prepare_document(project_data)",
  "validate_static_publish_document(&document)",
  "validate_static_publish_resource_limits(&document)?",
  "PageBuilderSanitizedStaticLandingProject::from_policy_evidence(",
  "verify_sanitized_static_landing_project(&result)?",
  "sanitized.verify_envelope_integrity()?",
]) {
  requireMarker(sanitizer, marker, "authoritative publish sanitizer");
}

for (const marker of [
  "pub struct PageBuilderSanitizedStaticLandingProject",
  "pub fn verify_envelope_integrity",
  "sanitization_hash(&sanitized_project, &policy_format, &policy_hash)",
  "policy_evidence.verify_integrity()",
  "PAGE_BUILDER_STATIC_SANITIZATION_FORMAT",
]) requireMarker(sanitizerEnvelope, marker, "portable sanitization identity");

for (const marker of [
  "pub struct PageBuilderStaticPublishPolicy",
  "pub struct PageBuilderStaticPublishPolicyEvidence",
  "pub struct PageBuilderStaticPublishPolicyDiagnostic",
  "pub enum PageBuilderStaticPublishPolicyError",
  "StaticPublishUrlKind::for_attribute(attribute).is_none()",
]) requireMarker(policyContract, marker, "portable static publish policy");
for (const marker of [
  "pub fn validate_static_publish_document",
  "ComponentChildren",
  "ComponentNode",
  "validate_component_node(",
  "validate_opaque_node(",
  "landing_event_handler_forbidden",
  "landing_false_boolean_attribute_omitted",
  "landing_opaque_node_not_renderable",
  "landing_component_children_opaque",
  "landing_url_rejected",
  "landing_css_value_rejected",
  "landing_style_rule_unbound",
  "landing_style_rule_orphaned",
  "landing_style_rule_empty",
  "landing_asset_url_rejected",
  "landing_metadata_url_rejected",
  "landing_metadata_url_invalid",
  "if values.is_empty()",
  "protocol-relative URLs are forbidden",
]) {
  requireMarker(publishPolicy, marker, "static publish policy");
}
const policyValidation = sliceBetween(
  publishPolicy,
  "pub fn validate_static_publish_document(",
  "fn validate_component_node(",
  "materialized static publish policy",
);
requireOrderedMarkers(
  policyValidation,
  [
    "let materialized = match fly::resolve_symbol_instances(document)",
    "validate_style_rules(&materialized, &policy, &mut diagnostics)",
    "validate_assets(&materialized, &policy, &mut diagnostics)",
    "validate_page_metadata(&materialized, &policy, &mut diagnostics)",
    "if !diagnostics.is_empty()",
  ],
  "static publish must validate the symbol-expanded document before returning evidence",
);
const dangerousTypes = sliceBetween(
  policyContract,
  "const DANGEROUS_COMPONENT_TYPES",
  "const FORBIDDEN_ATTRIBUTES",
  "dangerous component type policy",
);
forbidMarker(
  dangerousTypes,
  '"link"',
  "Fly link component must remain publishable",
);

const prepareDocument = sliceBetween(
  staticLanding,
  "pub(crate) fn prepare_document",
  "pub(crate) fn compile_prepared_document",
  "static landing prepare checkpoint",
);
requireOrderedMarkers(
  prepareDocument,
  [
    "document.ensure_stable_ids",
    "require_secure_resource_urls(&document)?;",
    "require_static_publish_policy(&document)?;",
  ],
  "pre-materialization static publish policy order",
);
const compilePrepared = sliceBetween(
  staticLanding,
  "pub(crate) fn compile_prepared_document",
  "pub(crate) fn render_policy",
  "exact materialized compiler checkpoint",
);
requireOrderedMarkers(
  compilePrepared,
  [
    "require_secure_resource_urls(document)?;",
    "require_static_publish_policy(document)?;",
    "build_static_landing_artifact_with_renderer",
  ],
  "exact materialized static publish policy order",
);
for (const marker of [
  "PageBuilderStaticPublishPolicyError::Rejected",
  "landing_static_publish_policy_integrity",
  "ValidationSeverity::Error",
]) {
  requireMarker(staticLanding, marker, "typed static publish policy mapping");
}
requireMarker(providerLib, "pub mod publish_sanitization;", "sanitizer export");
requireMarker(providerLib, "pub mod static_publish_policy;", "native policy validator export");
requireMarker(portsLib, "pub mod static_publish_policy;", "portable policy export");
requireMarker(portsLib, "pub mod publish_sanitization;", "portable sanitizer envelope export");
requireMarker(
  policyContract,
  "PageBuilderStaticPublishPolicyEvidence",
  "publish policy evidence export",
);

if (
  contract.pages_consumer.builder_sources.required !== true ||
  contract.pages_consumer.builder_sources.ordering !== "normalized_locale_ascending"
) {
  fail("atomic reviewed publish must require an ordered Page Builder source set");
}
const gateReads = contract.pages_consumer.transactional_gate_reads;
if (
  gateReads?.feature_settings !== "shared_lock_when_supported" ||
  gateReads?.scenario_baseline !== "shared_lock_when_present" ||
  gateReads?.sqlite !== "transaction_serialization"
) {
  fail("transactional feature/scenario gate read policy is invalid");
}
if (
  contract.pages_consumer.atomic_pipeline !==
    "service_and_public_transport_integrated" ||
  contract.pages_consumer.public_transport !==
    "graphql_http_admin_reviewed_cutover"
) {
  fail("reviewed publish service/public transport integration is not recorded");
}
if (contract.pages_consumer.transport.executed_evidence !== "pending") {
  fail("executed transport evidence must remain pending until verification runs");
}

for (const marker of [
  `pub struct ${contract.pages_consumer.input}`,
  `pub struct ${contract.pages_consumer.result}`,
  "pub struct PageBodyRevisionInput",
  "pub expected_version:",
  "pub expected_body_revisions:",
  "pub idempotency_key:",
  "pub runtime:",
]) {
  requireMarker(pagesDto, marker, "Pages atomic publish DTO");
}

const publishMethod = sliceBetween(
  pages,
  "pub async fn publish_reviewed",
  "fn require_builder_sources",
  "Pages atomic reviewed publish",
);
for (const marker of [
  "normalize_idempotency_key",
  "normalize_expected_body_revisions",
  "find_page_for_update",
  "find_publish_operation_in_tx",
  "publish_result_from_record(operation, true)",
  "txn.commit().await?",
]) {
  requireMarker(publishMethod, marker, "Pages idempotent publish path");
}
requireOrderedMarkers(
  publishMethod,
  contract.pages_consumer.new_operation_order,
  "Pages new publish operation",
);

// The scenario gate and the compilation may be computed before the
// transaction. That result is advisory: the transaction reuses it only for an
// equal fingerprint and never reads through the pool while it is open.
const precompiled = contract.pages_consumer.precompiled_evaluation;
if (
  precompiled.authoritative !== false ||
  precompiled.pool_reads_inside_transaction !== false
) {
  fail("precompiled evaluation must stay advisory and outside the transaction");
}
const publishTransaction = sliceBetween(
  pages,
  "self.find_page_for_update(&txn",
  "async fn precompile_reviewed_publish",
  "Pages publish transaction",
);
requireMarker(publishTransaction, precompiled.reuse, "Pages precompiled result reuse");
forbidMarker(publishTransaction, "self.db", "Pages publish transaction");
requireOrderedMarkers(
  sliceBetween(
    pages,
    `async fn ${precompiled.entrypoint}`,
    "fn uses_default_template",
    "Pages precompiled evaluation",
  ),
  precompiled.order,
  "Pages precompiled evaluation",
);
forbidMarker(
  pages,
  "pub async fn publish_reviewed_if_current",
  "reviewed publish service",
);
forbidMarker(
  pages,
  "PageBuilderPreviewRuntime::default()",
  "reviewed publish service",
);
for (const marker of [
  "type BuilderSourceSet = BTreeMap<String, String>",
  "atomic reviewed publish requires at least one Page Builder body",
  "sanitize_static_landing_project(&project_data)",
  "verify_sanitized_static_landing_project(&sanitized)",
  "compile_materialized_static_landing(",
  "materialized.identity.runtime_scenario_id",
  "materialized.identity.runtime_context_hash",
  "query().lock_shared().one(txn).await?",
]) {
  requireMarker(pages, marker, "Pages reviewed publish invariant");
}

for (const field of [
  "id",
  "tenant_id",
  "page_id",
  "idempotency_key",
  ...contract.pages_consumer.receipt.fields,
]) {
  requireMarker(receiptEntity, `pub ${field}:`, "publish receipt entity");
}
for (const marker of [
  "PagePublishOperations::TenantId",
  "PagePublishOperations::PageId",
  "PagePublishOperations::IdempotencyKey",
  ".unique()",
]) {
  requireMarker(receiptMigration, marker, "publish receipt migration");
}
requireMarker(
  pagesMigrations,
  "m20260721_000007_create_page_publish_operations",
  "publish receipt migration registration",
);
requireMarker(
  pagesEntities,
  "pub mod page_publish_operation;",
  "publish receipt entity registration",
);

for (const code of contract.pages_consumer.error_codes) {
  requireMarker(pagesErrors, code, "Pages typed publish error code");
  requireMarker(pagesErrors, `.with_error_code(${code})`, "Pages RichError mapping");
  requireMarker(pagesModule, code, "Pages module error export");
  requireMarker(pagesServices, code, "Pages service error export");
  requireMarker(pagesLib, code, "Pages crate error export");
}

requireMarker(
  JSON.stringify(contract.pages_consumer.rollback),
  "hash_match_without_activation_receipt",
  "rollback activation contract",
);

for (const forbidden of [
  "runtime_context: Set(",
  "raw_runtime_context",
  "publish_runtime_context: Set(",
  "context: Set(",
]) {
  if (
    pages.includes(forbidden) ||
    receiptEntity.includes(forbidden) ||
    receiptMigration.includes(forbidden) ||
    artifactStore.includes(forbidden) ||
    artifactEntity.includes(forbidden)
  ) {
    fail(`raw reviewed runtime context persistence is forbidden: ${forbidden}`);
  }
}

console.log("[verify-page-builder-publish-runtime-review] PASS");
