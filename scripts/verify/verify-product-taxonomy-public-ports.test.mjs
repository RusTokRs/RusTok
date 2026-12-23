import assert from 'node:assert/strict';
import test from 'node:test';
import { loadProductTaxonomySources, verifyProductTaxonomyPorts } from './verify-product-taxonomy-public-ports.mjs';
const sources = loadProductTaxonomySources();
test('current public Product Taxonomy and category image boundaries', () => {
  assert.deepEqual(verifyProductTaxonomyPorts(sources), []);
});
test('native database cannot enter the public contract', () => {
  assert.ok(verifyProductTaxonomyPorts({ ...sources, taxonomy: sources.taxonomy + '\nuse sea_orm::DatabaseTransaction;' })
    .some(x => x.includes('pure declaration taxonomy')));
});
test('a transport cannot silently use an unselected local image owner', () => {
  assert.ok(verifyProductTaxonomyPorts({ ...sources, graphql: sources.graphql + '\nuse rustok_product::category_image_admin::read_category_image;' })
    .some(x => x.includes('no direct owner helper')));
});
test('an image write cannot substitute pool lookup for the transaction fence', () => {
  const distribution = sources.distribution.replaceAll(/image_owner_key\(\s*TaxonomyConnection::Transaction\(&txn\)/g, 'image_owner_key(TaxonomyConnection::Connection(&self.db)');
  assert.ok(verifyProductTaxonomyPorts({ ...sources, distribution }).some(x => x.includes('selected owner transaction and retention')));
});
