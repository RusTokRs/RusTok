#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const fail = (message) => {
  console.error(`[verify-index-product-storefront-tag-hydration] ${message}`);
  process.exit(1);
};
const requireMarkers = (relative, markers) => {
  const source = read(relative);
  for (const marker of markers) {
    if (!source.includes(marker)) fail(`${relative} is missing ${marker}`);
  }
  return source;
};

const publishedTagPath = 'crates/modules/rustok-product/ports/src/storefront_tags.rs';
requireMarkers(publishedTagPath, [
  'const MAX_STOREFRONT_TAG_HYDRATION_PRODUCTS: usize = 48;',
  'pub struct ProductStorefrontTagHydrationRequest',
  'pub product_ids: Vec<Uuid>',
  'pub fallback_locale: String',
  'pub struct ProductStorefrontTagHydration',
  'pub struct ProductStorefrontTagHydrationItem',
  'pub trait ProductStorefrontTagReadPort',
  '`product_tags` is the only Product tag attachment source',
]);

const portPath = 'crates/modules/rustok-product/src/storefront_tag_read_port.rs';
const port = requireMarkers(portPath, [
  'async fn hydrate_storefront_product_tags(',
  'impl ProductStorefrontTagReadPort for CatalogService',
  'entities::product::Column::TenantId.eq(tenant_id)',
  'entities::product::Column::Id.is_in(request.product_ids.clone())',
  'products.len() != request.product_ids.len()',
  '.load_product_tag_map(',
  '.visible_published_product_ids_on(',
  '.load_product_tag_attachments(&tx, tenant_id, &request.product_ids)',
  'product.storefront_tag_scope_changed',
  'context.locale.as_str()',
  'Some(request.fallback_locale.as_str())',
  'request.product_ids',
  'tags: tags_by_product.remove(&product_id).unwrap_or_default()',
  'product.storefront_tag_product_missing',
]);
requireMarkers('crates/modules/rustok-product/ports/proto/rustok/product/product_catalog.proto', [
  'rpc HydrateStorefrontTags(StorefrontBatchRequest) returns (StorefrontTagHydrationResponse);',
  'rpc LoadStorefrontCardDetails(StorefrontBatchRequest) returns (StorefrontCardDetailsResponse);',
]);
requireMarkers('apps/server/src/services/product_catalog_deployment.rs', [
  '.with_storefront_tag_read_port(provider.clone())',
]);
for (const forbidden of [
  'rustok_index',
  'IndexQueryPage',
  'IndexValue',
  'legacy metadata-tag compatibility',
]) {
  if (port.includes(forbidden)) fail(`${portPath} Product owner capability contains retired coupling: ${forbidden}`);
}

const ownerTagsPath = 'crates/modules/rustok-product/src/services/catalog/tags.rs';
const ownerTags = requireMarkers(ownerTagsPath, [
  'pub(crate) async fn load_product_tag_map(',
  'product_tag::Column::TenantId.eq(tenant_id)',
  'product_tag::Column::ProductId.is_in(product_ids.iter().copied())',
  'load_product_tag_attachments(',
  'resolve_product_tag_attachments(',
  // Only transaction-bound reads use the native connection seam.
  '.read_taxonomy_term_names(',
  'port.read_term_names(',
  'conn.as_taxonomy_connection()',
  '.resolve_term_names_in_tx(txn,',
  'pub(crate) async fn load_product_tags_in<',
  'pub(crate) async fn sync_product_tags_in_tx(',
]);
for (const forbidden of [
  'metadata_has_tags_field',
  'extract_metadata_tags',
  'metadata.tags',
]) {
  if (ownerTags.includes(forbidden)) fail(`${ownerTagsPath} must not read Product tags from metadata: ${forbidden}`);
}

const helpersPath = 'crates/modules/rustok-product/src/services/catalog/helpers.rs';
const helpers = requireMarkers(helpersPath, [
  'pub fn normalize_tag_names(',
  'fn reject_reserved_tag_metadata(metadata: &Value) -> CommerceResult<()>',
  'product metadata key `tags` is reserved; use the typed tags field',
  'reject_reserved_tag_metadata(&payload)?;',
  'let normalized_tags = normalize_tag_names(&input_tags);',
]);
for (const forbidden of [
  'metadata_has_tags_field',
  'extract_metadata_tags',
  'normalize_metadata_tag_state',
  'strip_metadata_tags',
  'strip_reserved_tag_metadata',
]) {
  if (helpers.includes(forbidden)) fail(`${helpersPath} contains retired metadata-tag compatibility: ${forbidden}`);
}

const migrationPath = 'crates/modules/rustok-product/src/migrations/m20260813_000014_canonicalize_product_metadata_tags.rs';
requireMarkers(migrationPath, [
  'backfill_legacy_metadata_tags(&txn).await?',
  'normalize_term_route_key',
  '("module", PRODUCT_SCOPE_VALUE)',
  '("global", "")',
  'FROM taxonomy_term_route_keys',
  'INSERT INTO taxonomy_term_translations (',
  'INSERT INTO translation_changes (',
  'product_tag::ActiveModel',
  'object.remove("tags")',
  'ck_products_metadata_tags_absent',
  "CHECK (NOT (metadata ? 'tags')) NOT VALID",
  'VALIDATE CONSTRAINT',
]);

const migrationsPath = 'crates/modules/rustok-product/src/migrations/mod.rs';
requireMarkers(migrationsPath, [
  'mod m20260813_000014_canonicalize_product_metadata_tags;',
  'Box::new(m20260813_000014_canonicalize_product_metadata_tags::Migration)',
  '"m20260813_000014_canonicalize_product_metadata_tags"',
  'vec!["m20260812_000008_add_route_key_registry"]',
]);

requireMarkers('crates/modules/rustok-taxonomy/ports/src/lib.rs', [
  'pub trait TaxonomyTermNamesReadPort',
  'MAX_TAXONOMY_TERM_NAMES_PER_CALL',
  'context.require_policy(PortCallPolicy::read())?',
  'TAXONOMY_TERM_NAMES_READ_CLAIM',
]);
requireMarkers('crates/modules/rustok-taxonomy/src/term_names.rs', [
  'impl TaxonomyTermNamesReadPort for TaxonomyService',
  'authorize_term_names_read(&context)?',
  '.resolve_term_names(',
]);

const taxonomyContractId = 'taxonomy.term_names_read';
const taxonomyRegistryPath = 'crates/modules/rustok-taxonomy/contracts/taxonomy-fba-registry.json';
const taxonomyRegistry = JSON.parse(read(taxonomyRegistryPath));
const namesPort = taxonomyRegistry.ports?.find(({ name }) => name === 'TaxonomyTermNamesReadPort');
if (taxonomyRegistry.module !== 'taxonomy' ||
    taxonomyRegistry.contract_id !== taxonomyContractId ||
    Object.hasOwn(taxonomyRegistry, 'contract_version') ||
    namesPort?.owner !== 'taxonomy' ||
    namesPort.operations?.join(',') !== 'read_term_names' ||
    namesPort.deadline_required !== true ||
    namesPort.idempotency_required !== false ||
    !taxonomyRegistry.consumers?.some(({ module, profile }) =>
      module === 'product' && profile === 'catalog_term_names')) {
  fail('Taxonomy registry must declare the embedded Product term-name contract');
}
const taxonomyManifest = requireMarkers('crates/modules/rustok-taxonomy/rustok-module.toml', [
  'registry = "contracts/taxonomy-fba-registry.json"',
  'port = "TaxonomyTermNamesReadPort"',
  'profiles = ["embedded_native", "authenticated_grpc"]',
]);
const taxonomyProvider = taxonomyManifest.split('[fba.provider]')[1]?.split(/^\[/m)[0] ?? '';
const taxonomyIds = [...taxonomyProvider.matchAll(/^[ \t]*contract_id\s*=\s*"([^"]+)"[ \t]*(?:#[^\n]*)?$/gm)];
if (taxonomyIds.length !== 1 || taxonomyIds[0][1] !== taxonomyContractId ||
    /^[ \t]*contract_version\s*=/m.test(taxonomyProvider)) {
  fail('Taxonomy manifest must declare one current term-name contract ID');
}
requireMarkers('crates/modules/rustok-taxonomy/ports/proto/rustok/taxonomy/term_names.proto', [
  'package rustok.taxonomy.v1;',
  'rpc ReadTermNames(ReadTermNamesRequest) returns (ReadTermNamesResponse);',
]);
requireMarkers('crates/modules/rustok-product/src/bin/service.rs', [
  'taxonomy::provider_from_environment()?',
  'provider.with_taxonomy_term_names_port(Arc::new(taxonomy))',
]);

const taxonomyPath = 'crates/modules/rustok-taxonomy/src/services.rs';
requireMarkers(taxonomyPath, [
  'pub async fn resolve_term_names(',
  'resolve_by_locale_with_fallback(',
  '.unwrap_or_else(|| term.canonical_key.clone())',
]);
const taxonomyNormalizationPath = 'crates/modules/rustok-taxonomy/src/normalization.rs';
requireMarkers(taxonomyNormalizationPath, [
  'pub fn normalize_term_route_key(value: &str) -> Option<String>',
  'slug::slugify(value)',
]);

const productTagEvidencePath = 'crates/modules/rustok-commerce/tests/product_taxonomy_tags.rs';
const productTagEvidence = requireMarkers(productTagEvidencePath, [
  'metadata_tags_are_rejected_on_product_create',
  'metadata_tags_are_rejected_on_update_without_mutating_canonical_tags',
  'matches!(error, CommerceError::Validation(_))',
  'assert_eq!(reloaded.tags, vec!["sale".to_string()])',
]);
if (productTagEvidence.includes('legacy_metadata_tags_are_used_as_read_fallback')) {
  fail(`${productTagEvidencePath} still asserts retired metadata-tag read compatibility`);
}

const sourcePath = 'crates/modules/rustok-distribution/src/product_index/product.rs';
requireMarkers('crates/modules/rustok-product/src/index_projection.rs', [
  'product_tag_ids AS (',
  'jsonb_agg(product_tag.term_id ORDER BY product_tag.term_id) AS tag_ids',
  'LEFT JOIN product_tag_ids tags',
]);
const productSource = requireMarkers(sourcePath, [
  "COALESCE(tags.tag_ids, '[]'::jsonb) AS tag_ids",
  'many_field("tag_ids", IndexValueType::Uuid, true, false)',
]);
if (productSource.includes('metadata.tags') || productSource.includes("metadata->'tags'")) {
  fail(`${sourcePath} must not invent tag identities from metadata strings`);
}

const runtimePath = 'crates/modules/rustok-product/src/runtime.rs';
const runtime = requireMarkers(runtimePath, [
  'storefront_tag_read_port: Option<Arc<dyn ProductStorefrontTagReadPort>>',
  'storefront_tag_read_port: None',
  '.with_storefront_tag_read_port(catalog.clone())',
  'pub fn with_storefront_tag_read_port(',
  'pub fn storefront_tag_read_port(&self)',
  'pub fn external(read_port: Arc<dyn ProductCatalogReadPort>)',
]);
const externalStart = runtime.indexOf('pub fn external(read_port: Arc<dyn ProductCatalogReadPort>)');
const withTagStart = runtime.indexOf('pub fn with_storefront_tag_read_port(');
if (externalStart < 0 || withTagStart <= externalStart) fail('Product external runtime boundary markers are missing');
const externalBody = runtime.slice(externalStart, withTagStart);
if (externalBody.includes('with_storefront_tag_read_port')) {
  fail(`${runtimePath} external Product runtime must not silently install an embedded tag provider`);
}

const executorPath = 'crates/modules/rustok-distribution/src/product_index/storefront_shadow_executor.rs';
const executor = requireMarkers(executorPath, [
  'pub(crate) tag_hydration:',
  'Option<Result<ProductStorefrontTagHydration, ProductStorefrontIndexTagHydrationError>>',
  'ProductStorefrontIndexTagHydrationError',
  'TagReadPortUnavailable',
  'let tag_hydration = match projected.as_ref()',
  'self.hydrate_projected_tags(context, fallback_locale, projected)',
  'async fn hydrate_projected_tags(',
  '.storefront_tag_read_port()',
  '.map(|item| item.entity_id)',
  'ProductStorefrontTagHydrationRequest',
  'product_ids,',
  'fallback_locale,',
  '.hydrate_storefront_product_tags(',
]);
for (const forbidden of [
  'TaxonomyService',
  'taxonomy_term',
  'product_tag::',
  'DatabaseConnection',
  'query_all(',
  'query_one(',
]) {
  if (executor.includes(forbidden)) {
    fail(`${executorPath} must consume Product owner tag capability, not read storage/Taxonomy directly: ${forbidden}`);
  }
}
const projectedPosition = executor.indexOf('let projected = self');
const hydrationPosition = executor.indexOf('let tag_hydration = match projected.as_ref()');
if (projectedPosition < 0 || hydrationPosition <= projectedPosition) {
  fail('tag hydration must begin only after the raw Index page exists');
}

const publicProjectionPath = 'crates/modules/rustok-distribution/src/product_index/storefront_projection.rs';
requireMarkers(publicProjectionPath, [
  'value(&projected.items[0], "tag_ids")',
  'IndexValue::List(vec![IndexValue::Uuid(tag_id)])',
]);

console.log('[verify-index-product-storefront-tag-hydration] Product-owned relations and Taxonomy are the only Product tag authority; legacy metadata tags are migrated once and rejected from new writes/storage');
