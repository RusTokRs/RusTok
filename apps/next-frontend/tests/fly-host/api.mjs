/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

// Deterministic test boundary for the real Next production host. This is NOT the Rust server,
// an authorization test, or a substitute for exercising the real Product/Pricing/Cart services.
import { createServer } from 'node:http';
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';

const port = Number(process.env.FLY_HOST_API_PORT || 3311);
if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('Invalid FLY_HOST_API_PORT');

const variantId = '11111111-1111-4111-8111-111111111111';
const productId = '55555555-5555-4555-8555-555555555555';
const cartId = '22222222-2222-4222-8222-222222222222';
const sellerId = '77777777-7777-4777-8777-777777777777';
const requests = [];
const artifactHash = (identity) => createHash('sha256').update(identity).digest('hex');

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

// Real starter text and slugs, synthetic owner IDs and response projections.
const starterArticle = blueprint.content.blog.posts.find(post => post.slug === 'welcome-to-rustok' && post.publish);
const starterTopic = blueprint.content.forum.topics.find(topic => topic.slug === 'first-run-faq');
const starterCategory = blueprint.content.forum.categories.find(category => category.slug === starterTopic?.category_slug);
const starterSolution = starterTopic?.replies.find(reply => reply.is_solution);
if (!starterArticle || !starterTopic || !starterCategory || !starterSolution) {
  throw new Error('Missing canonical starter article, forum topic or accepted reply');
}
const forumTopicId = 'cccccccc-cccc-4ccc-8ccc-ccccccccccc1';
const forumCategoryId = 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb1';
const forumSolutionId = 'dddddddd-dddd-4ddd-8ddd-ddddddddddd1';
const forumShortId = 'cccccccccccc4ccc';
const timestamp = '2026-11-13T10:00:00Z';

// This is a fixture projection of the seed's plain text, not the Rust
// rich-text sanitizer or owner service. Keep text escaped and the doc typed.
function textView(text) {
  const paragraphs = text.split(/\n\s*\n/).map(value => value.trim()).filter(Boolean);
  const escape = value => value.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
  return {
    document: { type: 'doc', content: paragraphs.map(text => ({
      type: 'paragraph', content: [{ type: 'text', text }],
    })) },
    html: paragraphs.map(text => '<p>' + escape(text) + '</p>').join(''),
  };
}
function article(locale) {
  const translation = locale === blueprint.locale ? starterArticle : starterArticle.translations[locale];
  if (!translation) return null;
  return {
    id: 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1',
    effectiveLocale: locale, title: translation.title, slug: starterArticle.slug,
    excerpt: translation.excerpt, featuredImageUrl: null,
    authorId: null, authorProfile: null, categoryId: null, categoryName: null,
    tags: [], publishedAt: timestamp, version: 1, updatedAt: timestamp,
    seoTitle: null, seoDescription: null, content: textView(translation.content_markdown),
    contentPlainText: translation.content_markdown,
    publicComments: { availability: 'AVAILABLE', cachedSnapshot: false, items: [], total: 0 },
  };
}
const forumTopic = {
  id: forumTopicId, effectiveLocale: blueprint.locale, availableLocales: [blueprint.locale],
  categoryId: forumCategoryId, authorId: null,
  title: starterTopic.title, slug: starterTopic.slug,
  status: 'open', tagTerms: [], isPinned: starterTopic.is_pinned, isLocked: false,
  replyCount: 1, createdAt: timestamp, updatedAt: timestamp, solutionReplyId: forumSolutionId,
  voteScore: 0, coverUrl: null, quoteRevisionId: null, savedQuotes: [],
  body: textView(starterTopic.body_markdown), bodyPlainText: starterTopic.body_markdown,
  canManageSolution: false, canManageCover: false,
};
const forumReply = {
  id: forumSolutionId, effectiveLocale: blueprint.locale, topicId: forumTopicId, authorId: null,
  quoteRevisionId: null, savedQuotes: [],
  content: textView(starterSolution.body_markdown), contentPlainText: starterSolution.body_markdown,
  status: 'approved', parentReplyId: null, isSolution: true, createdAt: timestamp, updatedAt: timestamp,
};
const forumCategory = {
  id: forumCategoryId, effectiveLocale: blueprint.locale,
  name: starterCategory.name, slug: starterCategory.slug, description: starterCategory.description,
  icon: null, color: null, imageUrl: null, coverUrl: null, parentId: null,
  topicCount: 1, replyCount: 1,
};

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
  if (op === 'StorefrontHomePage' || op === 'StorefrontHomeStylesheet') {
    const locale = payload.variables?.locale;
    const english = locale === 'en';
    const russian = locale === 'ru';
    if (!english && !russian) return send(res, 200, { data: { storefrontHomePage: null } });
    const title = english ? 'Published RusToK site demo' : 'Опубликованная витрина RusToK';
    const home = {
      title,
      description: english ? 'Assigned published landing' : 'Назначенная опубликованная страница',
      landing: {
        locale, artifactHash: artifactHash('site-home-' + locale),
        html: `<section data-testid="published-site-home" class="demo-site-hero"><h1>${title}</h1><a href="${sectionHref(locale, 'blog')}">${english ? 'Read the blog' : 'Читать блог'}</a><a href="${sectionHref(locale, 'forum')}">${english ? 'Visit the forum' : 'Перейти на форум'}</a></section>`,
        css: '.demo-site-hero { color: rgb(10, 20, 30); }',
      },
    };
    return send(res, 200, { data: { storefrontHomePage: home } });
  }
  if (op === 'StorefrontSectionHome' || op === 'StorefrontSectionStylesheet') {
    const locale = payload.variables?.locale === 'ru' ? 'ru' : 'en';
    const home = payload.variables?.section === 'BLOG'
      ? { locale, html: blogHome, css: '', artifactHash: artifactHash('blog-' + locale) }
      : payload.variables?.section === 'FORUM'
        ? {
          locale, artifactHash: artifactHash('forum-' + locale), css: '',
          html: '<h1 data-rustok-forum-heading-fallback="home-v1">Smoke Forum layout</h1>' +
            '<div data-rustok-forum-workspace="listing-header-v1"></div>' +
            '<div data-rustok-forum-workspace="topics-v1"></div>' +
            '<div data-rustok-forum-workspace="v1"></div>',
        }
        : payload.variables?.section === 'FORUM_TOPIC'
          ? {
            locale, artifactHash: artifactHash('forum-topic-' + locale),
            // The host layer must win even against an authored important rule.
            css: ':scope { contain: none !important; isolation: auto !important; } .topic-layout-marker { color: rgb(20, 30, 40); background-image: url(./relative-proof.svg), url(?landing-probe=1); }',
            html: '<h1 data-rustok-forum-heading-fallback="topic-v1">Smoke Forum topic layout</h1>' +
              '<p class="topic-layout-marker" data-testid="topic-layout-marker" data-fly-target-id="topic-layout-marker">Published topic layout</p>' +
              '<a data-testid="authored-reply-fragment" href="#forum-reply-' + forumSolutionId + '">Authored fragment</a>' +
              '<div data-fly-action="{&quot;kind&quot;:&quot;toggle_visibility&quot;,&quot;target_id&quot;:&quot;topic-layout-marker&quot;}">' +
              '<div data-rustok-forum-workspace="opening-v1"></div></div>' +
              '<div data-rustok-forum-workspace="replies-v1"></div>' +
              '<div data-rustok-forum-workspace="v1"></div>',
          }
          : null;
    return send(res, 200, { data: { storefrontSectionHome: home } });
  }
  if (op === 'BlogCategories') return send(res, 200, { data: { blogCategories: { items: [], total: 0 } } });
  if (op === 'BlogTags') return send(res, 200, { data: { blogTags: { items: [], total: 0 } } });
  if (op === 'PublishedPosts') {
    const post = article(payload.variables?.filter?.locale);
    return send(res, 200, { data: { posts: { items: post ? [post] : [], nextCursor: null } } });
  }
  if (op === 'PublishedPost') {
    const post = payload.variables?.slug === starterArticle.slug ? article(payload.variables?.locale) : null;
    return send(res, 200, { data: { postBySlug: post } });
  }
  if (op === 'BlogReactionSnapshot') {
    return send(res, 200, { data: { reactionSnapshot: {
      catalog: { keys: ['like'], selectionMode: 'SINGLE', maxSelected: 1 },
      actorState: null, aggregates: [],
    } } });
  }
  if (op === 'StorefrontForumCategories') {
    return send(res, 200, { data: { forumStorefrontCategories: { items: [forumCategory], pageInfo: { totalCount: 1 } } } });
  }
  if (op === 'StorefrontForumAudienceTopics') {
    const categoryId = payload.variables?.categoryId;
    const items = !categoryId || categoryId === forumCategoryId ? [forumTopic] : [];
    return send(res, 200, { data: { forumStorefrontAudienceTopics: { items, nextCursor: null } } });
  }
  if (op === 'StorefrontForumTopicRouteDecision') {
    const { locale, shortId, slug } = payload.variables ?? {};
    const decision = locale === blueprint.locale && shortId === forumShortId && slug === starterTopic.slug
      ? {
        requestedLocale: locale, requestedShortId: shortId, requestedSlug: slug,
        disposition: 'CANONICAL', canonical: {
          topicId: forumTopicId, locale, shortId, slug,
          path: '/' + locale + '/forum/t/' + shortId + '/' + slug,
        },
      }
      : null;
    return send(res, 200, { data: { forumStorefrontTopicRouteDecision: decision } });
  }
  if (op === 'StorefrontForumTopic') {
    return send(res, 200, { data: {
      forumStorefrontAudienceTopic: payload.variables?.id === forumTopicId ? forumTopic : null,
    } });
  }
  if (op === 'StorefrontForumReplies') {
    return send(res, 200, { data: { forumStorefrontReplies: {
      items: payload.variables?.topicId === forumTopicId && !payload.variables?.after ? [forumReply] : [],
      nextCursor: null,
    } } });
  }
  if (op === 'StorefrontForumMemberCards') {
    return send(res, 200, { data: { forumMemberCards: [] } });
  }
  if (op === 'StorefrontCategoryStylesheet') {
    const locale = payload.variables?.locale || 'en';
    return send(res, 200, { data: { storefrontCategoryLayout: { locale, css: '.category-proof { color: red; }', artifactHash: artifactHash('category-' + locale) } } });
  }
  if (op === 'StorefrontPage' || op === 'StorefrontPageStylesheet') {
    const slug = payload.variables?.pageSlug;
    if (slug !== 'smoke' && slug !== 'withdrawn') return send(res, 200, { data: { selectedPage: null } });
    return send(res, 200, { data: { selectedPage: {
      id: 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', version: 1, status: slug === 'withdrawn' ? 'draft' : 'published', effectiveLocale: 'en',
      translation: { locale: 'en', title: 'Smoke landing', slug: 'smoke', metaTitle: null, metaDescription: null },
      landing: { locale: 'en', html, css: '#panel { color: rgb(1, 2, 3); }', artifactHash: artifactHash('test-page') },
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
