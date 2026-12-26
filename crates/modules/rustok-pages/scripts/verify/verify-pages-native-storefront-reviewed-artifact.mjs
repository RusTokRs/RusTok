#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const repoRoot = path.resolve(path.dirname(__filename), "..", "..", "..", "..", "..");
const read = (relativePath) =>
  fs.readFileSync(path.join(repoRoot, relativePath), "utf8");

const evidence = JSON.parse(
  read(
    "crates/modules/rustok-pages/contracts/evidence/pages-native-storefront-reviewed-artifact-source.json",
  ),
);
const cargo = read("crates/modules/rustok-pages/storefront/Cargo.toml");
const harness = read(
  "crates/modules/rustok-pages/storefront/tests/native_storefront_reviewed_artifact_sqlite.rs",
);
const nativeAdapter = read(
  "crates/modules/rustok-pages/storefront/src/transport/native_server_adapter.rs",
);
const reviewedPublish = read(
  "crates/modules/rustok-pages/src/services/page/reviewed_publish.rs",
);
const artifactService = read(
  "crates/modules/rustok-pages/src/services/page_builder_artifact.rs",
);
const failures = [];

const requireText = (content, value, label) => {
  if (!content.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (content, value, label) => {
  if (content.includes(value)) failures.push(`${label}: forbidden ${value}`);
};
const requireOrder = (content, values, label) => {
  let previous = -1;
  for (const value of values) {
    const index = content.indexOf(value, previous + 1);
    if (index < 0) {
      failures.push(`${label}: missing or out of order ${value}`);
      return;
    }
    previous = index;
  }
};
const between = (content, start, end, label) => {
  const startIndex = content.indexOf(start);
  const endIndex = content.indexOf(end, startIndex + start.length);
  if (startIndex < 0 || endIndex < 0) {
    failures.push(`${label}: unable to locate source slice`);
    return "";
  }
  return content.slice(startIndex, endIndex);
};

if (
  evidence.status !==
  "pages_native_storefront_reviewed_artifact_source_unvalidated"
) {
  failures.push(`evidence status mismatch: ${evidence.status}`);
}
if (!Array.isArray(evidence.execution) || evidence.execution.length !== 0) {
  failures.push("execution evidence must remain empty");
}
for (const [key, value] of Object.entries(evidence.validation ?? {})) {
  if (value !== false) failures.push(`validation.${key} must remain false`);
}
for (const [key, expected] of Object.entries({
  real_pages_reviewed_publish_used: true,
  page_builder_review_runtime_used: true,
  page_builder_authoritative_sanitization_reached_through_owner: true,
  page_builder_runtime_materialization_reached_through_owner: true,
  full_materialization_hash_retained: true,
  full_materialization_identity_retained: true,
  runtime_snapshots_retained: true,
  visible_channel_returned_published_landing: true,
  authoring_document_absent_from_public_response: true,
  hidden_channel_did_not_select_artifact: true,
  channel_variants_used_distinct_cache_keys: true,
  corrupted_materialization_record_rejected: true,
  corrupted_materialization_record_not_cached: true,
  cache_fill_follows_artifact_integrity: true,
  production_storefront_behavior_changed: false,
  production_page_builder_behavior_changed: false,
  production_database_schema_changed: false,
  node_published_relay_continuity_executed: false,
  ffa_promoted: false,
  fba_promoted: false,
})) {
  if (evidence.source_contract?.[key] !== expected) {
    failures.push(`source_contract.${key} must be ${expected}`);
  }
}

if (
  evidence.harness?.path !==
    "crates/modules/rustok-pages/storefront/tests/native_storefront_reviewed_artifact_sqlite.rs" ||
  evidence.harness?.test !==
    "native_storefront_returns_reviewed_artifact_for_visible_channel_and_refuses_unverified_fill" ||
  evidence.harness?.route !== "/api/fn/pages/storefront-data"
) {
  failures.push("reviewed artifact harness registration is invalid");
}

requireText(
  cargo,
  "rustok-page-builder",
  "reviewed artifact dev dependency",
);
for (const marker of [
  '#![cfg(feature = "ssr")]',
  "use rustok_pages_storefront as _;",
  "handle_server_fns_with_context",
  "TenantContextExtension(tenant.clone())",
  "ChannelContextExtension(channel.clone())",
  "PageBuilderReviewedPublishRuntime::new(",
  ".publish_reviewed(",
  "expected_version: draft.version",
  "PageBodyRevisionInput",
  "ReviewedPagePublishRuntimeInput",
  "assert!(artifact.materialization_hash.is_some())",
  "assert!(artifact.materialization_identity.is_some())",
  "assert!(artifact.runtime_snapshots.is_some())",
  'create_enabled_channel(&channel_service, tenant_id, "web", "Web")',
  'create_enabled_channel(&channel_service, tenant_id, "mobile", "Mobile")',
  'visible_page["landing"],',
  '"html": fixture.body_html,',
  '"css": fixture.css,',
  '"artifactHash": fixture.artifact_hash,',
  'assert!(visible_page.get("body").is_none())',
  'assert!(!visible.body.contains("flyPageMeta"))',
  'assert_eq!(hidden_response["selected_page"], serde_json::Value::Null)',
  "assert!(!hidden.body.contains(&fixture.artifact_hash))",
  "assert_eq!(hidden_cache.get_keys, visible_cache.get_keys)",
  "corrupt_artifact_document(&db, fixture.artifact_id).await?",
  "assert_ne!(corrupt.status, StatusCode::OK)",
  "after_corrupt_read.put_keys",
  "before_corrupt_read.put_keys",
  "PAGES_STOREFRONT_CACHE_TTL_SECS",
]) {
  requireText(harness, marker, "reviewed artifact route harness");
}

const routeTest = between(
  harness,
  "async fn native_storefront_returns_reviewed_artifact_for_visible_channel_and_refuses_unverified_fill(",
  "fn native_server_fn_router(",
  "reviewed artifact route test",
);
requireOrder(
  routeTest,
  [
    "let visible = call_storefront",
    "assert_eq!(visible.status, StatusCode::OK)",
    "let visible_cache = cache.snapshot()",
    "let hidden = call_storefront",
    "assert_eq!(hidden.status, StatusCode::OK)",
    "let hidden_cache = cache.snapshot()",
    "corrupt_artifact_document",
    "let before_corrupt_read = cache.snapshot()",
    "let corrupt = call_storefront",
    "assert_ne!(corrupt.status, StatusCode::OK)",
    "let after_corrupt_read = cache.snapshot()",
    "after_corrupt_read.put_keys",
    "before_corrupt_read.put_keys",
  ],
  "visible hidden corrupt ordering",
);

const publishOwner = between(
  reviewedPublish,
  "pub async fn publish_reviewed(",
  "fn require_builder_sources(",
  "reviewed publish owner",
);
requireOrder(
  publishOwner,
  [
    "normalize_expected_body_revisions",
    "input.runtime.try_into()",
    "enforce_expected_version",
    "load_working_bodies_in_tx",
    "builder_settings(tenant_id, Some(&txn), \"builder.publish.enabled\")",
    "if !builder_publish_enabled(settings.as_ref())",
    "load_scenario_baseline_in_tx(&txn, tenant_id, page_id)",
    "reviewed_publish_fingerprint(&builder_sources, baseline.as_ref())",
    "ensure_candidates_allowed(",
    "self.scenario_release.as_deref()",
    "compile_builder_sources_with_reviewed_runtime",
    "PageBuilderArtifactService::stage_compiled_in_tx",
    "PageBuilderArtifactService::bind_existing_body_in_tx",
    "apply_transition(&mut active, Some(PageTransition::Publish)",
    "txn.commit().await?",
  ],
  "reviewed publish transaction ordering",
);
const compileOwner = between(
  reviewedPublish,
  "fn compile_builder_sources_with_reviewed_runtime(",
  "fn builder_publish_enabled(",
  "reviewed compile owner",
);
requireOrder(
  compileOwner,
  [
    "reviewed.validate()",
    "reviewed.preview_runtime()",
    "sanitize_static_landing_project",
    "verify_sanitized_static_landing_project",
    "compile_materialized_static_landing",
    ".verify_integrity()",
    "materialization_hash",
    "materialization_identity",
    "runtime_snapshots",
  ],
  "sanitization materialization ordering",
);

const nativeOwner = between(
  nativeAdapter,
  "async fn storefront_pages_native(",
  '#[cfg(not(feature = "ssr"))]',
  "native storefront owner",
);
requireOrder(
  nativeOwner,
  [
    "pages_module_available_from_host(&runtime_ctx, tenant_id)",
    ".for_request_or_selected(",
    "get_public_by_slug_with_locale_fallback(",
    "public_channel_slug.as_deref()",
    "PageBuilderArtifactService::new(runtime_ctx.db_clone())",
    ".load_public_bound_artifact_with_fallback(",
    ".map(published_landing)",
  ],
  "native artifact selection before fill ordering",
);
// The public response carries the published landing as the artifact owner stored it: the body
// markup and stylesheet. It is never the authoring document or an artifact payload wrapper.
const landingProjection = between(
  nativeAdapter,
  "fn published_landing(artifact: rustok_pages::PublishedLandingArtifact) -> PublishedLanding {",
  "\n}\n",
  "published landing projection",
);
for (const marker of [
  "locale: artifact.locale,",
  "html: artifact.body_html,",
  "css: artifact.css,",
  "artifact_hash: artifact.artifact_hash,",
]) {
  requireText(landingProjection, marker, "published landing projection");
}
forbidText(landingProjection, "document_html", "published landing projection");
for (const forbidden of [
  "STATIC_LANDING_PAYLOAD_BODY_FORMAT",
  "fly_artifact_payload",
  "body.format == PAGE_BUILDER_DOCUMENT_FORMAT",
  "/api/pages/{page_id}/artifact?",
]) {
  forbidText(nativeOwner, forbidden, "native storefront owner derives nothing from the page body");
}

// Each step is checked inside the function that owns it: the order of calls, not the order in
// which helper functions happen to be declared in the file.
for (const [start, end, markers, label] of [
  [
    "pub async fn load_public_bound_artifact_with_fallback(",
    "pub(super) async fn load_public_bound_artifact_in_tx(",
    [
      "self.db.begin().await?",
      ".load_public_bound_artifact_in_tx(",
      "txn.commit().await?",
    ],
    "public read keeps the artifact authorization and read in a transaction",
  ],
  [
    "pub(super) async fn load_public_bound_artifact_in_tx(",
    "pub async fn has_public_bound_artifact_with_fallback(",
    [
      "resolve_public_binding_in_tx(",
      "load_public_artifact_in_tx(txn, &binding)",
    ],
    "public artifact read resolves visibility before reading the binding",
  ],
  [
    "async fn public_landing_locale_candidates_in_tx(",
    "fn artifact_model(",
    [
      'page.status == "published"',
      "page_is_visible_for_channel_in_tx(txn, tenant_id, page_id, channel_slug)",
      "return Ok(None);",
      "build_locale_candidates(",
    ],
    "status and channel visibility gate the locale candidates",
  ],
  [
    "async fn resolve_public_binding_in_tx(",
    "async fn public_landing_locale_candidates_in_tx(",
    ["public_landing_locale_candidates_in_tx(", "find_landing_bindings_batch_in_tx(", "bindings.remove(candidate)"],
    "visibility and locale selection precede the artifact read",
  ],
  [
    "async fn find_landing_bindings_batch_in_tx(",
    "async fn load_bound_artifact_in_tx(",
    ["page_body::Entity::find()", "page_published_landing_artifact::Entity::find()", "Some(&binding.locale)"],
    "landing binding follows the page body",
  ],
  [
    "async fn load_bound_artifact_in_tx(",
    "async fn find_canonical_artifact_in_tx(",
    [
      "page_static_landing_artifact::Entity::find_by_id(binding.artifact_id)",
      "PagesError::artifact_integrity(",
      "published_record(record)",
    ],
    "bound artifact read ends in the integrity check",
  ],
]) {
  requireOrder(between(artifactService, start, end, label), markers, `${label} ordering`);
}
requireText(artifactService, "verify_record(&record)?;", "artifact verification");
requireText(
  artifactService,
  "PageBuilderMaterializedStaticLandingArtifact",
  "materialization envelope reconstruction",
);

for (const forbidden of [
  "redis::",
  'cmd("SCAN")',
  'cmd("KEYS")',
  "PageCacheInvalidationPort",
  "publish_non_builder",
]) {
  forbidText(harness, forbidden, "reviewed artifact harness boundary");
}

if (failures.length > 0) {
  console.error("[verify-pages-native-storefront-reviewed-artifact] FAIL");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log(
  "[verify-pages-native-storefront-reviewed-artifact] PASS source_ready=true execution=pending",
);
