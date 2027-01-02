#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';
const read = (file) => fs.readFileSync(path.join(process.cwd(), file), 'utf8');
const requireText = (source, marker, label) => {
  if (!source.includes(marker)) throw new Error(`${label}: missing ${marker}`);
};
const contract = read('crates/libs/rustok-seo-targets/src/lib.rs');
const start = contract.indexOf('pub struct SeoTargetSitemapRequest');
const end = contract.indexOf('pub struct SeoTargetRegistryEntry', start);
const scope = contract.slice(start, end);
for (const marker of [
  'storage: rustok_api::StorageScope',
  'publication: Option<&',
  'storage.matches(scope.tenant_id)',
  'expected.channel_scope() == actual.channel_scope()',
  'expected.default_locale() == actual.default_locale()',
  'expected.enabled_locales().eq(actual.enabled_locales())',
  'expected.exact_candidates(locale) == actual.exact_candidates(locale)',
  'target_ids.len() > 100',
  'record.requested_locale.as_deref() != Some(locale)',
  'record.effective_locale != locale',
  'record.target_id != id',
  'record.target_kind != expected_kind',
  'if &seen != expected',
  'SeoTargetLoadScope::PublicRoute',
  'channel_slug: self.channel_slug()',
  'candidate.alternates.push(alternate.clone())',
]) requireText(scope, marker, 'selected sitemap materialization');
if (scope.includes('pub tenant_id:') || scope.includes('pub default_locale:')) {
  throw new Error('sitemap request must not accept an unbound Tenant locale');
}

const providers = [
  'crates/modules/rustok-blog/src/integrations/seo_targets.rs',
  'crates/modules/rustok-pages/src/seo_targets.rs',
  'crates/modules/rustok-product/src/seo_targets.rs',
  'crates/modules/rustok-taxonomy/src/seo_targets.rs',
];
for (const file of providers) {
  const source = read(file);
  const start = source.indexOf('async fn sitemap_candidates(');
  const end = source.indexOf('\n    }', start);
  const body = source.slice(start, end);
  requireText(body, 'request.validate_runtime(runtime)?', file);
  requireText(body, 'request.publication().is_some()', file);
  requireText(body.replace(/\s+/g, ''), 'request.materialize_selected(', file);
}
const forum = read('crates/modules/rustok-forum/src/seo_audience_targets.rs');
if (forum.split('selected_forum_sitemap(self, runtime, request,').length !== 3) {
  throw new Error('both registered Forum sitemap providers must consume the selected public owner');
}
requireText(forum.replace(/\s+/g, ''), 'request.materialize_selected(provider,runtime,&ids)', 'Forum selected candidate gate');
const product = read('crates/modules/rustok-product/src/seo_targets.rs');
requireText(product, 'request.channel_slug(),', 'selected product keyset');
for (const file of [
  'crates/modules/rustok-seo/src/services/sitemaps.rs',
  'crates/modules/rustok-seo/src/services/bulk.rs',
  'crates/modules/rustok-seo/src/services/diagnostics.rs',
]) {
  const source = read(file);
  if (source.includes('SeoTargetSitemapRequest {')) {
    throw new Error(`${file}: cannot construct an unvalidated sitemap request`);
  }
  requireText(source, 'SeoTargetSitemapRequest::', file);
}
console.log('SEO scoped sitemap candidate contract and selected owners verified');
