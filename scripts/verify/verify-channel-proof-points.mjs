import { existsSync, readdirSync, readFileSync } from 'node:fs';

const root = new URL('../../', import.meta.url);
// Dir-aware read: `foo.rs` may have been refactored into a `foo/` module dir.
const read = (path) => {
  const fileUrl = new URL(path, root);
  if (existsSync(fileUrl)) return readFileSync(fileUrl, 'utf8');
  const dirPath = path.endsWith('.rs') ? path.slice(0, -3) : path;
  const dirUrl = new URL(dirPath, root);
  if (existsSync(dirUrl)) {
    return readdirSync(dirUrl, { recursive: true })
      .filter((file) => String(file).endsWith('.rs'))
      .sort()
      .map((file) => readFileSync(new URL(`${dirPath}/${file}`, root), 'utf8'))
      .join('\n');
  }
  return readFileSync(fileUrl, 'utf8');
};
const fail = (message) => {
  console.error(`[verify-channel-proof-points] ${message}`);
  process.exit(1);
};
const assertContains = (source, marker, message) => {
  if (!source.includes(marker)) fail(message);
};
const assertAll = (path, markers) => {
  const source = read(path);
  for (const marker of markers) assertContains(source, marker, `${path} missing marker: ${marker}`);
  return source;
};

const pagesStorefront = assertAll('crates/modules/rustok-pages/storefront/src/transport/native_server_adapter.rs', [
  'PagesChannelAvailability::from_host(&runtime_ctx)',
  '.for_request_or_selected(',
  'normalize_channel_slug',
  '.get_public_by_slug_with_locale_fallback(',
  '.list_public_visible_with_locale_fallback(',
  'ctx.channel_slug.as_deref()',
]);
assertContains(pagesStorefront, "Pages channel '{}' is unavailable", 'pages storefront must return channel-binding denial context');

assertAll('crates/modules/rustok-pages/src/graphql/query.rs', [
  'PagesChannelAvailability::from_host(inputs.host())',
  '.for_request(tenant_id, Some(request_context))',
  'public_channel_slug(ctx)',
  'is_page_visible_for_channel',
  'public_request_rejects_inactive_pages_channel',
]);
assertAll('crates/modules/rustok-pages/src/channel_availability.rs', [
  'ActiveChannelSelectionPort',
  'resolve_verified_active_selection(',
  'CHANNEL_ACTIVE_SELECTION_CLAIM',
]);
assertAll('crates/modules/rustok-pages/src/services/page.rs', [
  'apply_public_page_channel_filter',
  'matching_page_channel_visibility_subquery',
  'normalize_public_channel_slug',
  'is_page_visible_for_channel',
]);
assertAll('crates/modules/rustok-pages/README.md', [
  'active Channel identity',
  'page_channel_visibility',
  'rustok-channel',
]);

const blogStorefront = assertAll('crates/modules/rustok-blog/storefront/src/transport/native_server_adapter.rs', [
  'BlogChannelAvailability::from_runtime',
  '.for_request(tenant_id, request_context)',
  'normalize_channel_slug',
  'read_published_post',
  'ctx.channel_slug.as_deref()',
]);
assertContains(blogStorefront, "Blog is not available for the current channel", 'blog storefront must return a channel-binding denial');
assertAll('crates/modules/rustok-blog/src/services/post/queries/single.rs', [
  'get_post_by_slug_on_channel',
  'is_post_visible_for_channel(&channel_slugs, channel_slug)',
  '.channel_is_public_visible(tenant_id, channel_slug)',
]);
const blogGraphql = assertAll('crates/modules/rustok-blog/src/graphql/query.rs', [
  'mod visibility;',
  'BlogGraphqlRuntimeData::attached(ctx).channel_availability()',
  '.for_request(tenant_id, request_context)',
  'public_channel_slug(ctx)',
]);
const blogGraphqlVisibility = assertAll('crates/modules/rustok-blog/src/graphql/query/visibility.rs', [
  'is_post_visible_for_channel',
]);
if ([blogGraphql, blogGraphqlVisibility, blogStorefront].some((source) => source.includes('ChannelService::new'))) {
  fail('Blog GraphQL and storefront must use the host-composed Channel availability port');
}
assertAll('crates/modules/rustok-blog/src/integrations/channel_availability.rs', [
  'ChannelSelection::IdAndSlug',
  'ChannelSelection::Slug(slug)',
  'CHANNEL_ACTIVE_SELECTION_CLAIM',
  'resolve_verified_active_selection(',
]);
assertAll('crates/modules/rustok-blog/src/graphql/query/tests.rs', [
  'public_request_rejects_inactive_blog_channel',
]);
assertAll('crates/modules/rustok-blog/src/integrations/seo_targets.rs', [
  // Channel-aware SEO resolution: public loads and route matches expose only
  // published posts visible for the requesting channel.
  'SeoTargetLoadScope::PublicRoute',
  '.get_post_with_locale_fallback_on_channel(',
  '.get_post_by_slug_on_channel(',
  'request.channel_slug',
]);
assertAll('crates/modules/rustok-blog/README.md', [
  'active Channel identities',
  'rustok-channel',
]);
assertAll('crates/modules/rustok-blog/CRATE_API.md', [
  'channel_slugs',
  'channel visibility',
]);

assertAll('crates/modules/rustok-commerce/src/storefront_shop_routes.rs', [
  'public_channel_identity_available(',
]);
const commerceChannel = assertAll('crates/modules/rustok-commerce/src/storefront_channel.rs', [
  'ChannelSelection::IdAndSlug',
  'type ActiveChannelRead = Arc<dyn ActiveChannelSelectionPort>',
  'host.shared_get::<Option<ActiveChannelRead>>()',
  'unwrap_or_else(|| host.shared_get::<ActiveChannelRead>())',
  'public_channel_identity_available_with_port(provider.as_deref(), tenant_id, request)',
]);
assertAll('crates/modules/rustok-channel/ports/src/active_selection.rs', [
  'identity.tenant_id != tenant_id',
  'id.is_some_and(|id| id != identity.id)',
  'slug.is_some_and(|slug| slug != &identity.slug)',
]);
const publicAdmission = commerceChannel
  .split('async fn public_channel_identity_available(')[1]
  ?.split('pub(crate) fn normalize_public_channel_slug(')[0];
if (!publicAdmission
  || !publicAdmission.includes('provider.ok_or_else(')
  || !publicAdmission.includes('resolve_verified_active_selection(')
  || !publicAdmission.includes('request.matches_binding(tenant_id)')
  || !publicAdmission.includes('channel.selection_projection_invalid')
  || !publicAdmission.includes('tokio::time::timeout(')
  || publicAdmission.includes('module_slug')
  || publicAdmission.includes('ChannelService::new')
  || publicAdmission.includes('get_channel_by_slug')) {
  fail('Shop and catalog admission must verify exact identity through the host-selected Channel port');
}
assertAll('crates/modules/rustok-commerce/src/graphql/catalog_channel.rs', [
  'public_channel_identity_available(host, tenant.id, request)',
]);
assertAll('crates/modules/rustok-commerce/src/graphql/query.rs', [
  'shop_route_channel_admitted(host, tenant.id, request)',
]);
assertAll('crates/modules/rustok-commerce/storefront/src/transport/mod.rs', [
  'shop_route_channel_admitted(Some(&host), tenant.id, &request)',
]);

assertAll('crates/modules/rustok-commerce/src/controllers/store/mod.rs', [
  'public_channel_identity_available_with_port(',
  'runtime.stored_channel_admission.as_deref()',
  "The current storefront channel is unavailable",
  'request_context',
]);
assertAll('crates/modules/rustok-commerce/src/graphql/mod.rs', [
  'public_channel_identity_available(host, tenant_id, request_context)',
  "The current storefront channel is unavailable",
]);
assertAll('crates/modules/rustok-commerce/storefront/src/transport/native_server_adapter.rs', [
  'request_context.channel_slug',
  'channel_resolution_source',
]);
assertAll('crates/modules/rustok-commerce/storefront/src/core/presentation.rs', [
  'channel_resolution_source',
  'channel_slug',
]);
assertAll('crates/modules/rustok-commerce/tests/support/mod.rs', [
  'rustok_channel::entities',
  'channel::Entity',
]);
assertAll('crates/modules/rustok-commerce/tests/pricing_service_test/resolve.rs', [
  'test_resolve_variant_price_matches_channel_slug_without_channel_id',
  'test_resolve_variant_price_prefers_channel_scoped_base_price',
  'test_resolve_variant_price_does_not_leak_channel_scoped_price',
]);
assertAll('crates/modules/rustok-commerce/docs/README.md', [
  'ChannelContext',
  'ChannelContext',
  'channel_slug',
]);
assertAll('crates/modules/rustok-commerce/README.md', [
  'ChannelContext',
  'rustok-channel',
  'without introducing a second sales-channel domain',
]);

// Channel gating is centralized in graphql/mod.rs and delegated to from the
// runtime queries.
assertAll('crates/modules/rustok-forum/src/graphql/mod.rs', [
  'async fn require_public_forum_channel_enabled(',
  'ForumChannelAvailability::from_host(inputs.host())',
]);
assertAll('crates/modules/rustok-forum/src/channel_availability.rs', [
  'ActiveChannelSelectionPort',
  'resolve_verified_active_selection(',
  'ChannelSelection::IdAndSlug',
]);
assertAll('crates/modules/rustok-forum/src/graphql/query_runtime.rs', [
  'require_public_forum_channel_enabled(ctx)',
  'public_channel_slug(ctx)',
  'async fn forum_storefront_replies(',
  'list_public_storefront_visible_with_locale_fallback',
  'Some(&PUBLIC_REPLY_STATUSES)',
]);
// Topic audiences use the tenant-scoped channel filter in the base topic query.
assertAll('crates/modules/rustok-forum/src/services/topic_visibility.rs', [
  'matching_topic_channel_access_subquery',
  'forum_topic_channel_access::Entity',
]);
// The list-side filter lives in `services/topic.rs` (`topic_visibility_list.rs`
// was folded into it); the pin follows the code instead of a path that no longer
// exists, otherwise the script aborted here and never checked the tail.
assertAll('crates/modules/rustok-forum/src/services/topic.rs', [
  'apply_tenant_scoped_storefront_channel_filter',
  'matching_tenant_topic_channel_access_subquery',
  'normalize_public_channel_slug',
]);
assertAll('crates/modules/rustok-forum/src/seo_targets.rs', [
  'channel_visible',
  'normalize_channel_slug',
  'request.channel_slug',
]);
assertAll('crates/modules/rustok-forum/README.md', [
  'rustok-channel',
  'channel-restricted topics',
  'channel access',
]);
assertAll('crates/modules/rustok-forum/docs/README.md', [
  'rustok-channel',
  'ActiveChannelSelectionPort',
]);

for (const path of [
  'crates/modules/rustok-channel/docs/implementation-plan.md',
  'crates/modules/rustok-channel/docs/README.md',
  'crates/modules/rustok-channel/README.md',
  'docs/modules/registry.md',
]) {
  assertAll(path, [
    'rustok-pages',
    'rustok-blog',
    'rustok-commerce',
    'rustok-forum',
    'verify:channel:proof-points',
  ]);
}

console.log('[verify-channel-proof-points] Channel-aware pages/blog/commerce/forum proof points and docs are source-locked');
