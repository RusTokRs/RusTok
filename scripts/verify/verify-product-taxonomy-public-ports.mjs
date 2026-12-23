// Source contract guard; actual SQL, CAS, policy and Media execution are tested separately.
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
const root = fileURLToPath(new URL('../../', import.meta.url));
const paths = {
  taxonomy: 'crates/modules/rustok-product/ports/src/taxonomy.rs',
  categoryImage: 'crates/modules/rustok-product/ports/src/category_image.rs',
  manifest: 'crates/modules/rustok-product/ports/Cargo.toml',
  native: 'crates/modules/rustok-product/src/ports/taxonomy.rs',
  imageOwner: 'crates/modules/rustok-product/src/category_image_admin.rs',
  distribution: 'crates/modules/rustok-distribution/src/product_taxonomy_port.rs',
  graphql: 'crates/modules/rustok-commerce/src/graphql/category_image_admin.rs',
  admin: 'crates/modules/rustok-product/admin/src/transport/category_image_native.rs',
  host: 'apps/server/src/services/host_runtime.rs',
};
export const loadProductTaxonomySources = () => Object.fromEntries(
  Object.entries(paths).map(([key, value]) => [key, readFileSync(path.join(root, value), 'utf8')]),
);
const compact = source => source.replace(/\s+/g, '');
export function verifyProductTaxonomyPorts(s) {
  const failures = [];
  const need = (source, fragment, label) => {
    if (!compact(source).includes(compact(fragment))) failures.push(label + ': missing ' + fragment);
  };
  const forbid = (source, fragment, label) => {
    if (compact(source).includes(compact(fragment))) failures.push(label + ': forbidden ' + fragment);
  };
  const order = (source, first, second, label) => {
    const a = compact(source).indexOf(compact(first));
    const b = compact(source).indexOf(compact(second));
    if (a < 0 || b <= a) failures.push(label + ': missing or reversed order');
  };
  for (const key of ['taxonomy', 'categoryImage']) {
    for (const fragment of ['sea_orm', 'rustok_core', 'rustok_product::', 'HostRuntimeContext']) {
      forbid(s[key], fragment, 'pure declaration ' + key);
    }
  }
  forbid(s.manifest, 'sea-orm', 'Product ports graph');
  forbid(s.manifest, 'rustok-core', 'Product ports graph');
  for (const marker of [
    "pub trait ProductTaxonomyPort<C, T, E, S>: TaxonomyTermNamesReadPort",
    "Connection(&'a C)", "Transaction(&'a T)", "txn: &T",
    'E: From<ProductTaxonomyCapabilityUnavailable>', 'ProductTaxonomyCapabilityUnavailable(',
    "conn: ProductTaxonomyConnection<'_, C, T>",
  ]) need(s.taxonomy, marker, 'portable borrowed collaboration');
  need(s.native, 'impl From<ProductTaxonomyCapabilityUnavailable> for CommerceError', 'native dependency failure mapping');
  need(s.native, 'rustok_core::error::Error::External(error.0.to_owned())', 'retryable unavailable mapping');
  forbid(s.native, 'pub trait ProductTaxonomyPort', 'single declaration');
  for (const key of ['graphql', 'admin']) {
    need(s[key], 'Option<', 'explicit selected binding');
    need(s[key], 'ProductCategoryImageAdminPort', 'public category-image capability');
    need(s[key], '.flatten()', 'explicit absence');
    need(s[key], '.read_category_image(', 'selected read');
    need(s[key], '.write_category_image(', 'selected write');
    need(s[key], 'authenticated_tenant_id: auth.tenant_id', 'trusted tenant binding');
    need(s[key], 'grant_type: auth.grant_type.clone()', 'trusted principal facts');
    forbid(s[key], 'rustok_product::category_image_admin', 'no direct owner helper');
  }
  need(s.categoryImage, 'pub trait ProductCategoryImageAdminPort', 'portable admin capability');
  for (const marker of [
    'ProductCatalogReadProfile::EmbeddedNative', 'ProductCatalogCommandProfile::EmbeddedNative',
    'write.selected_native_taxonomy_port()?', 'AuthPrincipalKind::from_authenticated_facts(',
    'context.authenticated_tenant_id != context.tenant_id',
    'security.get_scope(Resource::Taxonomy, action) != PermissionScope::All',
    'Permission::MEDIA_READ', 'self.policy.0.resolve(context.tenant_id)',
    'self.media.clone().ok_or_else(category_image_unavailable)',
  ]) need(s.imageOwner, marker, 'trusted selected category image owner');
  forbid(s.imageOwner, 'ProductTaxonomyPortFactory', 'image does not construct a second owner');
  order(s.host, 'host.with_shared_value(policy_reader)', 'attach_product_category_image_admin_port(host)', 'finalized policy before image binding');
  for (const marker of [
    'TaxonomyOwnerSnapshot::Transaction(txn)', 'TaxonomyOwnerSnapshot::Connection(connection)',
    'image_owner_key(TaxonomyConnection::Transaction(&txn)', 'apply_prepared_module_category_image_in_tx(&txn, prepared)',
    'writer.runtime.matches_public(&provider)', 'None if mutation.image_media_id.is_none()',
  ]) need(s.distribution, marker, 'selected owner transaction and retention');
  return failures;
}
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const failures = verifyProductTaxonomyPorts(loadProductTaxonomySources());
  if (failures.length) {
    console.error(failures.join('\n'));
    process.exitCode = 1;
  } else {
    console.log('Product Taxonomy and category image public boundary source contract OK');
  }
}
