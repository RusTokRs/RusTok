/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

// Deterministic test boundary for the real Next production host. This is NOT the Rust server,
// an authorization test, or a substitute for exercising the real Product/Pricing/Cart services.
import { createServer } from 'node:http';
import { readFileSync } from 'node:fs';

const port = Number(process.env.FLY_HOST_API_PORT || 3311);
if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('Invalid FLY_HOST_API_PORT');

const variantId = '11111111-1111-4111-8111-111111111111';
const productId = '55555555-5555-4555-8555-555555555555';
const cartId = '22222222-2222-4222-8222-222222222222';
const sellerId = '77777777-7777-4777-8777-777777777777';
const requests = [];

// Use the actual built-in authored destinations, keeping the rest of the
// fixture intentionally fake. This makes the mounted browser test sensitive
// to locale/link regressions in the starter blueprint itself.
const blueprint = JSON.parse(readFileSync(new URL(
  '../../../../crates/utils/rustok-starter/src/embedded/default_starter.json',
  import.meta.url,
), 'utf8'));
const authoredHome = blueprint.content.pages.find(page => page.assign_as_homepage);
function sectionHref(locale, section) {
  const body = locale === blueprint.locale ? authoredHome.body : authoredHome.translations[locale].body;
  const links = [];
  function visit(value) {
    if (value === null || typeof value !== 'object') return;
    if (typeof value.attributes?.href === 'string') links.push(value.attributes.href);
    Object.values(value).forEach(visit);
  }
  visit(body.document);
  const href = links.find(link => link === `/modules/${section}` || link === `/${locale}/modules/${section}`);
  if (!href) throw new Error(`Missing authored demo ${locale} ${section} link`);
  return href;
}

const product = {
  id: productId, status: 'published', handle: 'cup', sellerId, vendor: null,
  productType: null, tags: [], publishedAt: null, images: [], attributes: [],
  translations: [{ locale: 'en', title: 'Smoke Cup', handle: 'cup', description: 'Test product' }],
  variantAxes: [],
  variants: [{
    id: variantId, title: 'Cup', sku: 'CUP', combinationIdentity: null, axisValues: [],
    inventoryPolicy: 'deny', inventoryQuantity: 20, inStock: true, prices: [],
  }],
};
const quote = {
  id: productId, resolvedAt: '2026-11-13T10:00:00Z',
  resolutionContext: {
    currencyCode: 'AED', regionId: null, priceListId: null,
    channelId: null, channelSlug: null, quantity: 2,
  },
  variants: [{
    id: variantId,
    effectivePrice: {
      currencyCode: 'AED', amount: '10.00', compareAtAmount: null, discountPercent: null,
      onSale: false, priceListId: null, channelId: null, channelSlug: null,
      source: { priceId: '66666666-6666-4666-8666-666666666666', kind: 'base', ruleKind: null, adjustmentPercent: null },
    },
  }],
};
function emptyCart() {
  return {
    id: cartId, currencyCode: 'AED', localeCode: 'en', regionId: null, channelId: null, channelSlug: null,
    status: 'active', subtotalAmount: '0', adjustmentTotal: '0', shippingTotal: '0', totalAmount: '0',
    taxTotal: '0', email: null, countryCode: null, selectedShippingOptionId: null,
    lineItems: [], adjustments: [], deliveryGroups: [],
  };
}
let cart = emptyCart();
const action = JSON.stringify({
  kind: 'emit_event', event: 'buy_now',
  payload: { buyerHref: '/en/products/cup?currency=AED', variantId, quantity: 2 },
});
const html = `<section data-testid="real-landing">
  <span data-fly-island="cart_count" data-testid="real-count">0</span>
  <button type="button" data-testid="real-cart" data-fly-island="cart_trigger">Cart</button>
  <button type="button" data-testid="real-toggle" data-fly-action='{"kind":"toggle_visibility","target_id":"panel"}'>Toggle</button>
  <div id="panel" data-fly-target-id="panel" data-testid="real-panel">Panel</div>
  <button type="button" data-testid="real-buy" data-fly-action='${action}'>Buy</button>
</section>`;
const blogHome = `<section data-testid="published-blog-home">
  <h1>Published Blog smoke homepage</h1>
  <div data-rustok-blog-editorial="archive-v1"
    data-rustok-blog-archive-label="Browse the smoke archive"></div>
</section>`;

function send(res, status, data) {
  res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' });
  res.end(JSON.stringify(data));
}
createServer(async (req, res) => {
  if (req.url === '/__state' && req.method === 'GET') return send(res, 200, { requests, cart });
  if (req.url === '/__reset' && req.method === 'POST') {
    requests.length = 0;
    cart = emptyCart();
    return send(res, 200, { ok: true });
  }
  if (req.url?.startsWith('/api/seo/page-context')) return send(res, 200, null);
  if (req.url !== '/api/graphql' || req.method !== 'POST') return send(res, 404, { error: 'not found' });
  let input = '';
  for await (const chunk of req) input += chunk;
  let payload;
  try { payload = JSON.parse(input); } catch { return send(res, 400, { error: 'bad JSON' }); }
  const op = /\b(?:query|mutation)\s+(\w+)/.exec(payload.query ?? '')?.[1] ?? 'unknown';
  requests.push({ op, variables: payload.variables ?? null, tenant: req.headers['x-tenant-slug'] ?? null });
  if (op === 'EnabledModules') {
    return send(res, 200, { data: { storefrontEnabledModules: ['pages', 'cart', 'product', 'commerce', 'blog', 'forum'] } });
  }
  if (op === 'StorefrontHomepageWebRoutes') {
    return send(res, 200, { data: { storefrontHomepageWebRoutes: {
      defaultBlogSegment: 'blog', defaultForumSegment: 'forum',
      routes: [
        { locale: 'en', blogSegment: 'blog', forumSegment: 'forum' },
        { locale: 'ru', blogSegment: 'blog', forumSegment: 'forum' },
      ],
    } } });
  }
  if (op === 'StorefrontHomePage') {
    const locale = payload.variables?.locale;
    const english = locale === 'en';
    const russian = locale === 'ru';
    if (!english && !russian) return send(res, 200, { data: { storefrontHomePage: null } });
    const title = english ? 'Published RusToK site demo' : 'Опубликованная витрина RusToK';
    const home = {
      title,
      description: english ? 'Assigned published landing' : 'Назначенная опубликованная страница',
      landing: {
        locale, artifactHash: 'fake-site-home-' + locale,
        html: `<section data-testid="published-site-home" class="demo-site-hero"><h1>${title}</h1><a href="${sectionHref(locale, 'blog')}">${english ? 'Read the blog' : 'Читать блог'}</a><a href="${sectionHref(locale, 'forum')}">${english ? 'Visit the forum' : 'Перейти на форум'}</a></section>`,
        css: '.demo-site-hero { color: rgb(10, 20, 30); }',
      },
    };
    return send(res, 200, { data: { storefrontHomePage: home } });
  }
  if (op === 'StorefrontSectionHome') {
    const locale = payload.variables?.locale === 'ru' ? 'ru' : 'en';
    const home = payload.variables?.section === 'BLOG'
      ? { locale, html: blogHome, css: '', artifactHash: 'fake-blog-hash-' + locale }
      : payload.variables?.section === 'FORUM'
        ? {
          locale, artifactHash: 'fake-forum-hash-' + locale, css: '',
          html: '<h1 data-rustok-forum-heading-fallback="home-v1">Smoke Forum layout</h1>' +
            '<div data-rustok-forum-workspace="listing-header-v1"></div>' +
            '<div data-rustok-forum-workspace="topics-v1"></div>' +
            '<div data-rustok-forum-workspace="v1"></div>',
        }
        : null;
    return send(res, 200, { data: { storefrontSectionHome: home } });
  }
  if (op === 'BlogCategories') return send(res, 200, { data: { blogCategories: { items: [], total: 0 } } });
  if (op === 'BlogTags') return send(res, 200, { data: { blogTags: { items: [], total: 0 } } });
  if (op === 'PublishedPosts') {
    const items = payload.variables?.filter?.locale === 'en' ? [{
      id: 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1',
      effectiveLocale: 'en', title: 'Smoke platform article', slug: 'smoke-platform-article',
      excerpt: 'A published demonstration article', featuredImageUrl: null,
      authorId: null, authorProfile: null, categoryId: null, categoryName: null,
      tags: [], publishedAt: '2026-11-13T10:00:00Z',
    }] : [];
    return send(res, 200, { data: { posts: { items, nextCursor: null } } });
  }
  if (op === 'StorefrontForumCategories') {
    const items = [{
      id: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb1', effectiveLocale: 'en',
      name: 'Smoke community', slug: 'smoke-community', description: null,
      icon: null, color: null, imageUrl: null, coverUrl: null, parentId: null,
      topicCount: 1, replyCount: 0,
    }];
    return send(res, 200, { data: { forumStorefrontCategories: { items, pageInfo: { totalCount: 1 } } } });
  }
  if (op === 'StorefrontForumAudienceTopics') {
    const items = [{
      id: 'cccccccc-cccc-4ccc-8ccc-ccccccccccc1', effectiveLocale: 'en',
      categoryId: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb1', authorId: null,
      title: 'Smoke community discussion', slug: 'smoke-community-discussion',
      status: 'published', tagTerms: [], isPinned: false, isLocked: false,
      replyCount: 0, createdAt: '2026-11-13T10:00:00Z', solutionReplyId: null,
      voteScore: 0, coverUrl: null,
    }];
    return send(res, 200, { data: { forumStorefrontAudienceTopics: { items, nextCursor: null } } });
  }
  if (op === 'StorefrontPage') {
    return send(res, 200, { data: { selectedPage: {
      id: 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', version: 1, status: 'published', effectiveLocale: 'en',
      translation: { locale: 'en', title: 'Smoke landing', slug: 'smoke', metaTitle: null, metaDescription: null },
      landing: { locale: 'en', html, css: '#panel { color: rgb(1, 2, 3); }', artifactHash: 'fake-test-hash' },
    } } });
  }
  if (op === 'StorefrontCommerceProduct') return send(res, 200, { data: { storefrontProduct: product } });
  if (op === 'StorefrontProductPricing') return send(res, 200, { data: { storefrontPricingProduct: quote } });
  if (op === 'StorefrontCart') return send(res, 200, { data: { storefrontCart: cart } });
  if (op === 'CreateStorefrontCart') return send(res, 200, { data: { createStorefrontCart: { cart } } });
  if (op === 'AddStorefrontCartLineItem') {
    const item = payload.variables?.input ?? {};
    cart = { ...cart, subtotalAmount: '20.00', totalAmount: '20.00', lineItems: [{
      id: '33333333-3333-4333-8333-333333333333', cartId, productId, variantId: item.variantId,
      sku: 'CUP', title: 'Cup', quantity: item.quantity, unitPrice: '10.00', totalPrice: '20.00',
      currencyCode: 'AED', shippingProfileSlug: null, sellerId,
    }] };
    return send(res, 200, { data: { addStorefrontCartLineItem: cart } });
  }
  return send(res, 200, { errors: [{ message: `Unexpected mock operation ${op}` }] });
}).listen(port, '0.0.0.0', () => console.log(`Fly Next test API listening on ${port}`));
