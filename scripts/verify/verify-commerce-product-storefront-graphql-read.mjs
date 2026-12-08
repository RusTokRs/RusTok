#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "../..");

function read(relativePath) {
  const filePath = path.join(root, relativePath);
  if (fs.existsSync(filePath)) return fs.readFileSync(filePath, "utf8");
  const dirRelative = relativePath.endsWith(".rs") ? relativePath.slice(0, -3) : relativePath;
  const dirPath = path.join(root, dirRelative);
  if (fs.existsSync(dirPath)) {
    return fs.readdirSync(dirPath)
      .filter((file) => file.endsWith(".rs"))
      .map((file) => fs.readFileSync(path.join(dirPath, file), "utf8"))
      .join("\n");
  }
  return fs.readFileSync(filePath, "utf8");
}

function fail(message) {
  console.error(`commerce Product storefront GraphQL read guard failed: ${message}`);
  process.exitCode = 1;
}

function requireText(source, text, message) {
  if (!source.includes(text)) fail(message);
}

function forbidText(source, text, message) {
  if (source.includes(text)) fail(message);
}

function resolverSlice(source, name, nextName) {
  const start = source.indexOf(`async fn ${name}(`);
  if (start < 0) {
    fail(`missing resolver ${name}`);
    return "";
  }
  const end = nextName ? source.indexOf(`async fn ${nextName}(`, start + 1) : -1;
  return source.slice(start, end < 0 ? source.length : end);
}

// The module adapter (src/ports) implements the capabilities; the request/response
// contracts and scope-specific unavailability codes are published by the ports package.
const ports = read("crates/modules/rustok-product/src/ports.rs");
const contractsTypes = read("crates/modules/rustok-product/ports/src/types.rs");
const contractsPorts = read("crates/modules/rustok-product/ports/src/ports.rs");
for (const required of [
  "async fn list_filtered_published_products(",
  "LIST_FILTERED_PUBLISHED_PRODUCTS_OPERATION",
  "async fn read_storefront_product_projection(",
  "READ_STOREFRONT_PRODUCT_PROJECTION_OPERATION",
  "async fn list_legacy_storefront_products(",
  "LIST_LEGACY_STOREFRONT_PRODUCTS_OPERATION",
  "list_legacy_storefront_products_with_locale_fallback(",
]) {
  requireText(ports, required, `Product storefront read capability must contain ${required}`);
}
for (const required of [
  "pub struct FilteredPublishedProductsRequest",
  "pub query: StorefrontProductListQuery",
  "pub enum StorefrontProductProjectionSubject",
  "pub struct StorefrontProductProjectionRequest",
  "pub struct LegacyStorefrontProductsRequest",
  "pub struct LegacyStorefrontProductList",
  "pub struct LegacyStorefrontProductListItem",
]) {
  requireText(contractsTypes, required, `Product storefront read capability must contain ${required}`);
}
for (const required of [
  "product.filtered_published_list_unavailable",
  "filtered product listing is unavailable",
  "product.storefront_projection_unavailable",
  "product.legacy_storefront_list_unavailable",
]) {
  requireText(contractsPorts, required, `Product storefront read capability must contain ${required}`);
}

// The public-shape freeze slices the published contract declarations.
const publishedStart = contractsTypes.indexOf("pub struct PublishedProductsRequest");
const filteredStart = contractsTypes.indexOf("pub struct FilteredPublishedProductsRequest", publishedStart);
const published = contractsTypes.slice(publishedStart, filteredStart);
for (const forbidden of ["search", "category_id", "sort_by", "attribute_filters", "query:"]) {
  forbidText(
    published,
    forbidden,
    `existing PublishedProductsRequest public shape must not gain filtered field ${forbidden}`,
  );
}

const filteredOwner = resolverSlice(
  read("crates/modules/rustok-product/src/ports/catalog_read.rs"),
  "list_filtered_published_products",
  "load_storefront_product_card_details",
);
for (const required of [
  "CatalogService::list_published_products_in_brand_scope(",
  "request.query",
  "request.brand_id",
]) {
  requireText(filteredOwner, required, `filtered Product owner read must preserve ${required}`);
}

const ownerQueries = read("crates/modules/rustok-product/src/services/catalog/queries.rs");
for (const required of [
  "list_legacy_storefront_products_with_locale_fallback(",
  "Column::Status.eq(entities::product::ProductStatus::Active)",
  "Column::PublishedAt.is_not_null()",
  "product_channel_visibility_condition(",
  "Column::Vendor.eq(vendor)",
  "Column::ProductType.eq(product_type)",
  "types::effective_product_title_search(search)",
  "product_title_search_condition(",
  "order_by_desc(entities::product::Column::PublishedAt)",
  "order_by_desc(entities::product::Column::CreatedAt)",
  ".and_then(normalize_shipping_profile_slug)",
  "extract_shipping_profile_slug(&product.metadata)",
  "unwrap_or_else(|| \"default\".to_string())",
  "get_published_product_by_id_with_locale_fallback(",
  "apply_public_channel_inventory_to_product(",
  "localize_product_response(",
]) {
  requireText(ownerQueries, required, `Product owner storefront compatibility source must contain ${required}`);
}

const source = read("crates/modules/rustok-commerce/src/graphql/product_catalog.rs");
const storefront = resolverSlice(source, "storefront_product_catalog", "storefront_product_catalog_facets");
const admin = resolverSlice(source, "admin_product_catalog", null);

for (const required of [
  "StorefrontProductListQuery::try_new_with_attribute_filters(",
  ".with_pagination(page, per_page)",
  "PortActor::service(\"commerce-storefront-graphql\")",
  "let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2)",
  "tokio::time::timeout_at(deadline, async {",
  "deadline.saturating_duration_since(tokio::time::Instant::now())",
  "if owner_context.deadline_ms == Some(0)",
  "public_channel_slug.as_deref()",
  "CommerceGraphqlRuntimeData::product_storefront_catalog_list_runtime",
  "ProductStorefrontCatalogListRuntime::missing_binding",
  ".list_filtered_published_products(",
  "rustok_product::FilteredPublishedProductsRequest",
  "fallback_locale: Some(tenant.default_locale.clone())",
  "public_channel_slug,",
  "query: list_query",
  "product_catalog_port_error(&port_context, error, \"storefront_product_catalog\")",
]) {
  requireText(storefront, required, `storefront Product catalog resolver must contain ${required}`);
}

for (const forbidden of [
  "CatalogService::new",
  ".list_published_products_with_query(",
  "product::Entity::find",
  "product_translation::Entity::find",
]) {
  forbidText(storefront, forbidden, `storefront Product catalog resolver must not contain ${forbidden}`);
}

for (const required of [
  ".list_admin_products(",
  "product_catalog_port_error(&port_context, error, \"admin_product_catalog\")",
]) {
  requireText(admin, required, `admin Product catalog cutover must remain intact: ${required}`);
}
forbidText(source, "CatalogService::new", "Product GraphQL catalog module must not construct CatalogService");

const localeScope = read("apps/server/src/middleware/locale.rs");
const graphqlInlet = read("apps/server/src/controllers/graphql.rs");
requireText(localeScope, "SiteLocaleAdmission::new(", "host locale middleware must supply site admission");
requireText(graphqlInlet, "request = request.data(site_locales)", "HTTP GraphQL must carry site admission");
requireText(source, "SiteLocaleAdmission::resolve(", "public Product catalog must enforce site admission");

const legacySource = read("crates/modules/rustok-commerce/src/graphql/query.rs");
const legacyDetail = resolverSlice(legacySource, "storefront_product", "storefront_products");
const legacyList = resolverSlice(
  legacySource,
  "storefront_products",
  "load_storefront_customer_order",
);

for (const required of [
  "super::require_storefront_channel_enabled(ctx)",
  "Storefront catalog reads must use the current tenant",
  "storefront_catalog_locale(",
  "request_public_channel_slug(ctx)",
  "StorefrontProductProjectionSubject::ProductId",
  "StorefrontProductProjectionSubject::Handle",
  "PortActor::service(\"commerce-storefront-graphql\")",
  ".with_deadline(std::time::Duration::from_secs(2))",
  "product_catalog_read_runtime_for_current_graphql_scope(",
  ".read_port()",
  ".read_storefront_product_projection(",
  "rustok_product::StorefrontProductProjectionRequest",
  "fallback_locale: Some(tenant.default_locale.clone())",
  "public_channel_slug,",
  "product_catalog_port_error(",
  "legacy_storefront_product",
  "Either `id` or non-empty `handle` is required",
]) {
  requireText(
    legacyDetail,
    required,
    `legacy storefront Product detail owner cutover must contain ${required}`,
  );
}
for (const forbidden of [
  "CatalogService::new",
  ".get_published_product_by_handle_with_locale_fallback(",
  ".get_product_with_locale_fallback(",
  "apply_public_channel_inventory_to_product(",
  "product::Entity::find",
]) {
  forbidText(
    legacyDetail,
    forbidden,
    `legacy storefront Product detail owner cutover must not contain ${forbidden}`,
  );
}

for (const required of [
  "super::require_storefront_channel_enabled(ctx)",
  "Storefront catalog reads must use the current tenant",
  "storefront_catalog_locale(",
  "page must be at least 1 and per_page must be between 1 and 48",
  "request_public_channel_slug(ctx)",
  "PortActor::service(\"commerce-storefront-graphql\")",
  ".with_deadline(std::time::Duration::from_secs(2))",
  "product_catalog_read_runtime_for_current_graphql_scope(",
  ".read_port()",
  ".list_legacy_storefront_products(",
  "rustok_product::LegacyStorefrontProductsRequest",
  "fallback_locale: Some(tenant.default_locale.clone())",
  "public_channel_slug,",
  "vendor: filter.vendor",
  "product_type: filter.product_type",
  "search: filter.search",
  "product_catalog_port_error(",
  "legacy_storefront_products",
  "shipping_profile_slug: Some(item.shipping_profile_slug)",
  "commerce.storefront_products",
]) {
  requireText(
    legacyList,
    required,
    `legacy storefront Product list owner cutover must contain ${required}`,
  );
}
for (const forbidden of [
  "product::Entity::find()",
  "product_channel_visibility_condition(",
  "product_translation_title_search_condition(",
  "load_product_list_items(",
  "CatalogService::new",
]) {
  forbidText(
    legacyList,
    forbidden,
    `legacy storefront Product list owner cutover must not contain ${forbidden}`,
  );
}

for (const required of [
  '"PRODUCT_VALIDATION"',
  '"PRODUCT_TEMPORARILY_UNAVAILABLE"',
  'extensions.set("correlation_id", context.correlation_id.to_string())',
]) {
  requireText(source, required, `shared Product GraphQL PortError mapper must contain ${required}`);
}
for (const forbidden of ["Error::new(error.message)", 'extensions.set("message", error.message)']) {
  forbidText(source, forbidden, `Product GraphQL owner errors must not expose ${forbidden}`);
}

if (!process.exitCode) {
  console.log("commerce Product storefront GraphQL read guard: source contract OK");
}
