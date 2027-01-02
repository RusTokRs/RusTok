#!/usr/bin/env node

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { containsMarker } from "./lib/forum-source-verification.mjs";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

const paths = {
  graphql: "crates/modules/rustok-forum/src/graphql/category_route_query.rs",
  graphqlMod: "crates/modules/rustok-forum/src/graphql/mod.rs",
  routeOwner: "crates/modules/rustok-forum/src/services/category_route.rs",
  audienceOwner: "crates/modules/rustok-forum/src/services/category_audience_read.rs",
  audienceInline: "crates/modules/rustok-forum/src/services/category_audience_read.rs",
  model: "crates/modules/rustok-forum/storefront/src/model.rs",
  graphqlAdapter:
    "crates/modules/rustok-forum/storefront/src/transport/graphql_adapter.rs",
  nextApi: "apps/next-frontend/packages/rustok-forum/src/api/forum.ts",
  nativeAdapter:
    "crates/modules/rustok-forum/storefront/src/transport/native_server_adapter.rs",
  nativeShared:
    "crates/modules/rustok-forum/storefront/src/transport/native_server_adapter.rs",
  transportMod: "crates/modules/rustok-forum/storefront/src/transport/mod.rs",
  storefrontLib: "crates/modules/rustok-forum/storefront/src/lib.rs",
  contract:
    "crates/modules/rustok-forum/contracts/forum-category-route-storefront-transport.json",
  contractTest:
    "crates/modules/rustok-forum/tests/category_route_storefront_transport_contract.rs",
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
  if (!containsMarker(content, marker)) failures.push(`${label}: missing ${marker}`);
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
  "pub(crate) struct ForumCategoryRouteQuery",
  "async fn forum_storefront_category_route(",
  "require_module_enabled(ctx, MODULE_SLUG)",
  "runtime.category_route_service(db.clone())",
  "StorageScope::graphql(ctx, None)?",
  ".resolve(storage, &locale, &slug, Some(default_locale))",
  "ForumPublicationLocale::admit_route(",
  ".category_route(&route_service, storage, resolution)",
  "if !forum_channel_enabled(ctx).await?",
  "runtime.category_audience_read_service(db.clone())",
  "ForumCategoryReadTransport::Graphql",
  "ForumCategoryReadOperation::SelectedCategory",
  "get_authenticated_storefront_list_visible_with_audience_context",
  "get_public_storefront_visible_with_locale_fallback",
  "GqlForumStorefrontCategoryRouteDisposition",
  "GqlForumStorefrontCategoryRouteDescriptor",
  "GqlForumStorefrontCategoryRouteResolution",
]) {
  requireText(source.graphql, marker, paths.graphql);
}

for (const marker of [
  "mod category_route_query;",
  "category_route_query::ForumCategoryRouteQuery",
  "GqlForumStorefrontCategoryRouteDescriptor",
  "GqlForumStorefrontCategoryRouteDisposition",
  "GqlForumStorefrontCategoryRouteResolution",
]) {
  requireText(source.graphqlMod, marker, paths.graphqlMod);
}

for (const marker of [
  "pub struct ForumCategoryRouteService",
  "pub async fn resolve(",
  "pub alias_id: Option<Uuid>",
  ".resolve_category_route(",
]) {
  requireText(source.routeOwner, marker, paths.routeOwner);
}

for (const marker of [
  "pub struct ForumCategoryAudienceReadService",
  "get_public_storefront_visible_with_locale_fallback",
]) {
  requireText(source.audienceOwner, marker, paths.audienceOwner);
}
for (const marker of [
  "get_authenticated_storefront_list_visible_with_audience_context",
  "enforce_scope(&security, Resource::ForumCategories, Action::List)",
  "storefront selected category",
]) {
  requireText(source.audienceInline, marker, paths.audienceInline);
}

for (const marker of [
  "StorefrontForumCategoryRouteDisposition",
  "StorefrontForumCategoryRouteDescriptor",
  "StorefrontForumCategoryRouteResolution",
  "category_route_payload_uses_graphql_enum_and_field_names",
]) {
  requireText(source.model, marker, paths.model);
}

for (const marker of [
  "forumStorefrontCategoryRoute",
  "requestedLocale requestedSlug disposition",
  "categoryId locale slug path",
  "resolve_storefront_category_route_graphql",
]) {
  requireText(source.graphqlAdapter, marker, paths.graphqlAdapter);
}

for (const marker of [
  "endpoint = \"forum/storefront-category-route\"",
  "expect_context::<HostRuntimeContext>()",
  "extract::<TenantContext>()",
  "extract::<OptionalAuthContext>()",
  "extract::<RequestContext>()",
  "StorageScope::admitted(&tenant, auth.as_ref(), None)",
  ".resolve(storage, &locale, &slug, Some(default_locale))",
  "ForumCategoryRouteService::new(db.clone())",
  "ForumCategoryAudienceReadService::with_audience_facts",
  "ForumCategoryReadTransport::NativeServer",
  "ForumCategoryReadOperation::SelectedCategory",
  "get_authenticated_storefront_list_visible_with_audience_context",
  "get_public_storefront_visible_with_locale_fallback",
  "map_native_category_route_resolution",
  "ForumPublicationLocale::admit_route(",
  ".category_route(&route_service, storage, resolution)",
  ".matches_canonical(",
]) {
  requireText(source.nativeAdapter, marker, paths.nativeAdapter);
}
requireText(
  source.nativeShared,
  '.for_request(tenant_id, request)',
  paths.nativeShared,
);

for (const adapter of ["graphqlAdapter", "nextApi"]) {
  const query = source[adapter].match(/query StorefrontForumCategoryRoute[\s\S]*?canonical \{/)?.[0] ?? "";
  requireText(query, "forumStorefrontCategoryRoute(locale: $locale, slug: $slug)", paths[adapter]);
  forbidText(query, "tenantId", paths[adapter]);
}
forbidText(source.graphql, "tenant_id", paths.graphql);

for (const marker of [
  "pub async fn resolve_storefront_category_route(",
  "resolve_storefront_category_route_server",
  "resolve_storefront_category_route_graphql",
]) {
  requireText(source.transportMod, marker, paths.transportMod);
}

for (const marker of [
  "StorefrontForumCategoryRouteDescriptor",
  "StorefrontForumCategoryRouteDisposition",
  "StorefrontForumCategoryRouteResolution",
  "resolve_storefront_category_route",
]) {
  requireText(source.storefrontLib, marker, paths.storefrontLib);
}

for (const marker of [
  "graphql_route_resolution_rechecks_exact_category_visibility",
  "native_route_resolution_uses_trusted_context_and_same_owners",
  "storefront_deep_link_uses_existing_category_list_permission_boundary",
  "public_dto_and_adapters_have_graphql_native_parity",
  "transport_slice_does_not_mount_or_add_seo_policy",
]) {
  requireText(source.contractTest, marker, paths.contractTest);
}

for (const marker of [
  "FORUM-24N exposes visibility-safe category route decisions",
  "FORUM-24O mounts the canonical localized category route",
]) {
  requireText(source.docs, marker, paths.docs);
}

for (const marker of [
  "alias_id: Option",
  "alias_reason",
  "GqlForumStorefrontCategoryRouteGone",
  "StatusCode::",
  "Redirect::",
  "hreflang",
  "schema.org",
]) {
  forbidText(source.graphql, marker, paths.graphql);
  forbidText(source.nativeAdapter, marker, paths.nativeAdapter);
  forbidText(source.graphqlAdapter, marker, paths.graphqlAdapter);
}

if (contract) {
  if (contract.task !== "FORUM-24N") {
    failures.push(`${paths.contract}: task must be FORUM-24N`);
  }
  if (contract.status !== "source_ready_maintainer_execution_pending") {
    failures.push(`${paths.contract}: unexpected source status`);
  }
  if (contract.graphql?.field !== "forumStorefrontCategoryRoute") {
    failures.push(`${paths.contract}: unexpected GraphQL field`);
  }
  if (contract.graphql?.arguments?.join(",") !== "locale,slug" ||
      contract.authorization?.storage_scope_source !== "active_request") {
    failures.push(`${paths.contract}: category route must use active request storage and path arguments`);
  }
  if (contract.route?.gone_supported !== false) {
    failures.push(`${paths.contract}: category gone must remain unsupported`);
  }
  if (contract.route?.alias_id_exposed !== false) {
    failures.push(`${paths.contract}: alias id must remain private`);
  }
  if (
    contract.authorization?.authenticated_method !==
    "get_authenticated_storefront_list_visible_with_audience_context"
  ) {
    failures.push(`${paths.contract}: storefront list visibility method is required`);
  }
  if (contract.authorization?.authenticated_permission_boundary !== "forum_categories:list") {
    failures.push(`${paths.contract}: storefront category list permission is required`);
  }
  if (contract.authorization?.canonical_category_rechecked_before_disclosure !== true) {
    failures.push(`${paths.contract}: exact visibility recheck is required`);
  }
  if (contract.authorization?.alias_existence_never_authorizes_disclosure !== true) {
    failures.push(`${paths.contract}: aliases must not authorize disclosure`);
  }
  if (contract.parity?.graphql_and_native_use_same_route_owner !== true) {
    failures.push(`${paths.contract}: route owner parity is required`);
  }
  if (contract.parity?.graphql_and_native_use_same_category_audience_owner !== true) {
    failures.push(`${paths.contract}: audience owner parity is required`);
  }
  if (contract.compatibility?.category_route_mounted_in_host !== false) {
    failures.push(`${paths.contract}: category host mount must remain out of scope`);
  }
  if (contract.compatibility?.http_status_mapping_changed !== false) {
    failures.push(`${paths.contract}: HTTP status mapping must remain unchanged`);
  }
  if (contract.compatibility?.seo_or_hreflang_changed !== false) {
    failures.push(`${paths.contract}: SEO and hreflang must remain unchanged`);
  }
  if (contract.verification?.executed_by_implementation_agent !== false) {
    failures.push(`${paths.contract}: execution must not be claimed`);
  }
}

if (failures.length > 0) {
  console.error("forum category route storefront transport verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("forum category route storefront transport verification passed");
