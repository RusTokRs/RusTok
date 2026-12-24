#!/usr/bin/env node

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
    failures.push(`${relativePath}: required admin category/sort file is missing`);
    return "";
  }
  return readFileSync(absolutePath, "utf8");
}

function requireText(source, marker, message) {
  const matches = marker instanceof RegExp ? marker.test(source) : source.includes(marker);
  if (!matches) failures.push(message);
}

const files = {
  controls: read("crates/modules/rustok-product/admin/src/catalog_controls.rs"),
  ui: read("crates/modules/rustok-product/admin/src/ui/catalog_admin.rs"),
  transport: read("crates/modules/rustok-product/admin/src/catalog_transport.rs"),
  graphql: read("crates/modules/rustok-product/admin/src/transport/admin_catalog_graphql.rs"),
  native: read("crates/modules/rustok-product/admin/src/transport/admin_catalog_native.rs"),
  ownerTypes: read("crates/modules/rustok-product/ports/src/catalog_query_input.rs"),
  ownerQuery: read("crates/modules/rustok-product/src/services/catalog/admin_queries.rs"),
  graphqlRoot: read("crates/modules/rustok-commerce/src/graphql/product_catalog.rs"),
  plan: read("crates/modules/rustok-product/docs/implementation-plan.md"),
};

for (const marker of ["ProductAdminListInput", "category_id", "sort_by", "sort_direction", "published_at", "created_at", "desc", "asc"]) {
  requireText(files.controls, marker, `admin controls must retain ${marker}`);
}
for (const marker of ['name="category_id"', 'name="sort_by"', 'name="sort_direction"', "build_product_admin_list_input", "provide_context(catalog_controls)", "fetch_catalog_search_options", "super::leptos::ProductAdmin"]) {
  requireText(files.ui, marker, `admin UI must retain ${marker}`);
}
const listFacade = files.transport.split("async fn fetch_products(")[1]?.split("pub(crate) async fn")[0] ?? "";
for (const [adapter, call] of [
  ["native", /admin_catalog_native::fetch_products\(\s*tenant_id,\s*locale,\s*controls,?\s*\)/],
  ["GraphQL", /admin_catalog_graphql::fetch_products\(\s*token,\s*tenant_slug,\s*tenant_id,\s*locale,\s*controls,?\s*\)/],
]) {
  requireText(listFacade, call, `admin transport facade must forward the complete list controls to ${adapter}`);
}
for (const marker of ["adminProductCatalog", "AdminProductCatalogFilter", "categoryId", "sortBy", "sortDirection", "primaryCategoryId"]) {
  requireText(files.graphql, marker, `admin GraphQL adapter must retain ${marker}`);
}
for (const marker of ["product/admin/catalog-list", "AdminProductListQuery::try_from_transport", ".list_admin_products(", "PRODUCTS_LIST"]) {
  requireText(files.native, marker, `admin native adapter must retain ${marker}`);
}
const nativeList = files.native.split("async fn fetch_products(")[1]?.split("#[cfg")[0] ?? "";
requireText(
  nativeList,
  /product_admin_catalog_list_native\([\s\S]*?controls\.category_id,\s*controls\.sort_by,\s*controls\.sort_direction,\s*controls\.attribute_filters,\s*controls\.page,\s*controls\.per_page,?\s*\)/,
  "admin native list must forward category and both sort fields in the owner request's argument order",
);
const graphqlFilter = files.graphql.split("fn build_admin_product_catalog_filter(")[1]?.split("pub(crate) async fn")[0] ?? "";
for (const field of ["category_id", "sort_by", "sort_direction"]) {
  requireText(
    graphqlFilter,
    new RegExp(`\\b${field}:\\s*controls\\.${field}\\b`),
    `admin GraphQL list filter must map ${field} from the supplied controls`,
  );
}
const graphqlList = files.graphql.split("async fn fetch_products(")[1]?.split("pub(crate) async fn")[0] ?? "";
requireText(
  graphqlList,
  /filter:\s*build_admin_product_catalog_filter\(\s*controls,\s*true\s*\)/,
  "admin GraphQL list must use the paginated list filter",
);
for (const marker of ["AdminProductListQuery", "status must be `draft`, `active`, or `archived`", "category_id", "sort_by", "sort_direction"]) {
  requireText(files.ownerTypes, marker, `owner input must retain ${marker}`);
}
for (const marker of ["TenantId.eq(tenant_id)", "Column::Status.eq(", "PrimaryCategoryId.is_in(subtree)", "order_by_asc", "order_by_desc", "Id)"]) {
  requireText(files.ownerQuery, marker, `owner execution must retain ${marker}`);
}
// The Commerce root consumes the Product owner read port (`list_admin_products`)
// instead of reaching into the owner service; the port is the sanctioned seam.
for (const marker of ["async fn admin_product_catalog", "require_commerce_permission", "product_query_tenant", "list_admin_products("]) {
  requireText(files.graphqlRoot, marker, `admin GraphQL root must retain ${marker}`);
}
requireText(
  files.plan,
  "Connect admin search/status/category and deterministic date sorting",
  "implementation plan must retain the completed admin category/sort slice",
);
requireText(
  files.plan,
  "verify-product-admin-category-sort.mjs",
  "implementation plan must list the admin category/sort guard",
);

if (failures.length > 0) {
  console.error("product admin category/sort verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("product admin category/sort verification passed");
