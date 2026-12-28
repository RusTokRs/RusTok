#!/usr/bin/env node

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

const paths = {
  owner: "crates/modules/rustok-forum/src/services/category_route.rs",
  servicesMod: "crates/modules/rustok-forum/src/services/mod.rs",
  error: "crates/modules/rustok-forum/src/error.rs",
  migration:
    "crates/modules/rustok-taxonomy/src/migrations/m20260812_000008_add_route_key_registry.rs",
  provider: "crates/modules/rustok-distribution/src/forum_taxonomy_port.rs",
  lookup: "crates/modules/rustok-taxonomy/src/module_term_lookup.rs",
  decision: "DECISIONS/2026-03-29-forum-slug-locale-contract.md",
  contract:
    "crates/modules/rustok-forum/contracts/forum-category-route-identity-owner.json",
  contractTest: "crates/modules/rustok-forum/tests/category_route_identity_contract.rs",
  sqliteTest: "crates/modules/rustok-forum/tests/taxonomy_read_wiring.rs",
  docs: "crates/modules/rustok-forum/docs/README.md",
};

function read(relativePath) {
  const absolutePath = path.join(repoRoot, relativePath);
  if (!existsSync(absolutePath)) {
    failures.push(`${relativePath}: expected file is missing`);
    return "";
  }
  return readFileSync(absolutePath, "utf8");
}

function requireText(content, marker, label) {
  if (!content.includes(marker)) failures.push(`${label}: missing ${marker}`);
}

function forbidText(content, marker, label) {
  if (content.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
}

const source = Object.fromEntries(
  Object.entries(paths).map(([key, value]) => [key, read(value)]),
);

let contract = null;
try {
  contract = JSON.parse(source.contract);
} catch (error) {
  failures.push(`${paths.contract}: invalid JSON (${error.message})`);
}

for (const marker of [
  "pub struct ForumCategoryRouteService",
  "pub async fn canonical_descriptor(",
  "pub async fn resolve(",
  "format!(\"/{locale}/forum/c/{slug}\")",
  "storage: StorageScope",
  ".resolve_category_route(",
  ".load_scoped_categories(",
  ".rows::<forum_category::Entity>()",
  "storage.predicate::<forum_category_lifecycle::Entity>()",
  ".filter(forum_category::Column::Id.not_in_subquery(archived))",
  "ForumCategoryRouteDisposition::Canonical",
  "ForumCategoryRouteDisposition::Redirect",
]) {
  requireText(source.owner, marker, paths.owner);
}

for (const marker of [
  "TaxonomyService::resolve_term_route_for_module_in(",
  "m.scope_type == TaxonomyScopeType::Module",
  "m.scope_value.as_deref() == Some(FORUM_MODULE_SLUG)",
]) {
  requireText(source.provider, marker, paths.provider);
}
for (const marker of [
  "for candidate_locale in &locales",
  "route_source_alias_id(conn, tenant_id, &route)",
  "Taxonomy route registry key has multiple alias sources",
]) {
  requireText(source.lookup, marker, paths.lookup);
}

for (const marker of [
  "mod category_route;",
  "ForumCategoryRouteDescriptor",
  "ForumCategoryRouteDisposition",
  "ForumCategoryRouteResolution",
  "ForumCategoryRouteService",
]) {
  requireText(source.servicesMod, marker, paths.servicesMod);
}

for (const marker of [
  "CategoryRouteNotFound",
  "FORUM_CATEGORY_ROUTE_NOT_FOUND",
  "CategoryRouteResolutionConflict",
  "FORUM_CATEGORY_ROUTE_RESOLUTION_CONFLICT",
]) {
  requireText(source.error, marker, paths.error);
}

for (const marker of [
  "pk_taxonomy_term_route_keys",
  ".col(TaxonomyTermRouteKeys::TenantId)",
  ".col(TaxonomyTermRouteKeys::Kind)",
  ".col(TaxonomyTermRouteKeys::ScopeType)",
  ".col(TaxonomyTermRouteKeys::ScopeValue)",
  ".col(TaxonomyTermRouteKeys::Locale)",
  ".col(TaxonomyTermRouteKeys::RouteKey)",
]) {
  requireText(source.migration, marker, paths.migration);
}

for (const marker of [
  "Category slug is a locale-aware translation field",
  "requested -> explicit fallback -> en",
  "hierarchy moves do not change this route",
]) {
  requireText(source.decision, marker, paths.decision);
}

for (const marker of [
  "graphql_injected_category_route_resolves_alias_and_canonical_metadata",
  "category_redirect_rejects_a_provider_target_outside_the_storage_scope",
]) {
  requireText(source.sqliteTest, marker, paths.sqliteTest);
}

for (const marker of [
  "owner_uses_locale_aware_category_slug_and_existing_unique_route_key",
  "resolver_is_bounded_lifecycle_safe_and_fail_closed_on_ambiguity",
  "owner_is_exported_without_transport_storage_or_visibility_policy",
]) {
  requireText(source.contractTest, marker, paths.contractTest);
}

for (const marker of [
  "`/{locale}/forum/c/{slug}`",
  "Category route reads use the admitted `StorageScope`",
  "locale fallback and hides archived Forum categories",
]) {
  requireText(source.docs, marker, paths.docs);
}

for (const marker of [
  "async_graphql",
  "axum::",
  "#[server",
  "ForumCategoryAudienceVisibilityService",
  "ChannelService",
  "require_module_enabled",
  "forum_category_route_aliases",
  "INSERT INTO",
  "UPDATE ",
  "DELETE FROM",
  "StatusCode::",
  "tenant_id",
]) {
  forbidText(source.owner, marker, paths.owner);
}

if (contract) {
  if (contract.task !== "FORUM-24L") {
    failures.push(`${paths.contract}: task must be FORUM-24L`);
  }
  if (contract.status !== "source_ready_maintainer_execution_pending") {
    failures.push(`${paths.contract}: unexpected source status`);
  }
  if (contract.owner !== "ForumCategoryRouteService") {
    failures.push(`${paths.contract}: unexpected owner`);
  }
  if (contract.route?.canonical_shape !== "/{locale}/forum/c/{slug}") {
    failures.push(`${paths.contract}: unexpected canonical route`);
  }
  if (contract.route?.hierarchy_embedded_in_path !== false) {
    failures.push(`${paths.contract}: hierarchy must stay out of the flat route`);
  }
  if (contract.route?.hierarchy_move_changes_route !== false) {
    failures.push(`${paths.contract}: hierarchy moves must not change the route`);
  }
  if (contract.persistence?.new_migration !== false) {
    failures.push(`${paths.contract}: new migration must remain false`);
  }
  if (contract.resolution?.storage_binding !== "StorageScope" ||
      contract.persistence?.route_registry_owner !== "rustok-taxonomy") {
    failures.push(`${paths.contract}: route registry owner or storage binding drift`);
  }
  if (contract.resolution?.exact_archived_route_falls_through !== false) {
    failures.push(`${paths.contract}: archived exact route must not fall through`);
  }
  if (contract.authorization?.owner_authorizes_storefront_disclosure !== false) {
    failures.push(`${paths.contract}: route owner must not authorize disclosure`);
  }
  if (contract.compatibility?.seo_or_hreflang_changed !== false) {
    failures.push(`${paths.contract}: SEO and hreflang must remain out of scope`);
  }
  if (contract.verification?.executed_by_implementation_agent !== false) {
    failures.push(`${paths.contract}: execution must not be claimed`);
  }
}

if (failures.length > 0) {
  console.error("forum category route identity owner verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("forum category route identity owner verification passed");
