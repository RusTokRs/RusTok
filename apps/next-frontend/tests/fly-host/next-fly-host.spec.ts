/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { expect, test, type Page, type Response, type Locator } from '@playwright/test';
import { readFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { resolve } from 'node:path';

// Unlike the component harness, this exercises Next's production bundle, actual routes, React
// hydration and router. Only the API is fake; it says nothing about deployed backend policy/CSP.
const api = `http://127.0.0.1:${Number(process.env.FLY_HOST_API_PORT || 3311)}`;
const variantId = '11111111-1111-4111-8111-111111111111';
const englishArticle = 'Welcome to RusToK: a universal modular platform';
const russianArticle = 'Добро пожаловать в RusToK: универсальная модульная платформа';
const faqTitle = 'Часто задаваемые вопросы (FAQ) по первому запуску сервера';
const faqPath = '/ru/forum/t/cccccccccccc4ccc/first-run-faq';
const acceptedReplyId = 'dddddddd-dddd-4ddd-8ddd-ddddddddddd1';
type MockRequest = {
  op: string;
  variables: { input?: { variantId?: string; quantity?: number }; quantity?: number; currencyCode?: string } | null;
  tenant: string | null;
};
type MockState = { requests: MockRequest[] };

type CspViolation = { directive: string; disposition: SecurityPolicyViolationEvent['disposition'] };
declare global {
  interface Window {
    __rustokCspViolations?: CspViolation[];
  }
}

async function observeCsp(page: Page) {
  // Run before any document scripts or styles. Keep only bounded directive
  // names, never the nonce, URL, or potentially sensitive sample text.
  await page.addInitScript(() => {
    const violations: CspViolation[] = [];
    window.__rustokCspViolations = violations;
    document.addEventListener('securitypolicyviolation', (event) => {
      violations.push({ directive: event.effectiveDirective, disposition: event.disposition });
    });
  });
}

async function enforcedCspViolations(page: Page) {
  return page.evaluate(async () => {
    // Allow render-triggered violation events to reach the document listener.
    await new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
    const violations = window.__rustokCspViolations;
    if (!violations) throw new Error('CSP observer was not installed');
    return violations
      .filter(({ disposition }) => disposition === 'enforce')
      .map(({ directive }) => directive);
  });
}

function assertStrictDocumentPolicy(response: Response | null): string {
  expect(response?.status()).toBe(200);
  const policy = response?.headers()['content-security-policy'] ?? '';
  const nonce = policy.match(/'nonce-([^']+)'/)?.[1];
  expect(Boolean(nonce), 'production document has a CSP nonce').toBe(true);
  expect(policy).toContain("script-src-attr 'none'");
  expect(policy).toContain("style-src-attr 'none'");
  expect(policy).not.toMatch(/unsafe-inline|unsafe-eval/);
  expect(response?.headers()['cache-control']).toContain('no-store');
  if (!nonce) throw new Error('Missing production document nonce');
  return nonce;
}

async function assertLandingStylesheet(page: Page, link: Locator): Promise<string> {
  await expect(link).toHaveCount(1);
  await expect.poll(() => link.evaluate((element) => {
    const sheet = element as HTMLLinkElement;
    const url = new URL(sheet.href);
    return {
      active: Boolean(sheet.sheet),
      correctOrigin: url.origin === location.origin,
      documentBase: url.pathname === location.pathname,
      scoped: Boolean(sheet.closest('.fly-page-container')?.getAttribute('data-fly-landing-scope')),
    };
  })).toEqual({ active: true, correctOrigin: true, documentBase: true, scoped: true });
  const href = await link.getAttribute('href');
  if (!href) throw new Error('Missing published stylesheet href');
  return new URL(href, page.url()).href;
}

test('production CSP keeps published Forum styles active across client navigation', async ({ page }) => {
  test.skip(process.env.FLY_HOST_NEXT_MODE === 'dev', 'requires the enforced production policy');
  await observeCsp(page);

  const resources = new Set<string>();
  const observeResource = async (route: import('@playwright/test').Route) => {
    const url = new URL(route.request().url());
    resources.add(url.pathname + url.search);
    await route.fulfill({ contentType: 'image/svg+xml', body: '<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>' });
  };
  await page.route('**/relative-proof.svg', observeResource);
  await page.route('**/*?landing-probe=1', observeResource);
  const response = await page.goto('/ru/modules/forum', { waitUntil: 'load' });
  const documentNonce = assertStrictDocumentPolicy(response);
  const documentTimeOrigin = await page.evaluate(() => performance.timeOrigin);
  const layoutStyle = page.locator('[data-rustok-forum-layout-host] .fly-page-container:visible > link[data-fly-landing-styles="true"]');
  const topicMarker = page.locator('[data-testid="topic-layout-marker"]:visible');
  const faq = page.getByRole('link', { name: faqTitle, exact: true });
  await expect(faq).toHaveAttribute('href', faqPath);
  const visibleLanding = page.locator('[data-rustok-forum-layout-host] .fly-page-container:visible');
  await expect(visibleLanding).toHaveCount(1);
  await expect(visibleLanding).toHaveCSS('isolation', 'isolate');
  await expect(visibleLanding).toHaveCSS('contain', 'layout style');
  // The fixture index has no authored CSS. Host containment is bundled, so
  // the document needs no inline style element for this publication.
  await expect(layoutStyle).toHaveCount(0);
  expect(await enforcedCspViolations(page)).toEqual([]);

  await faq.click();
  await expect(page).toHaveURL(new RegExp(faqPath + '$'));
  // Production RSC streaming can retain a hidden copy; assert the one
  // actually rendered to the customer, never a positional first match.
  await expect(topicMarker).toHaveCount(1);
  await expect(topicMarker).toHaveCSS('color', 'rgb(20, 30, 40)');
  await expect(visibleLanding).toHaveCSS('contain', 'layout style');
  await expect(visibleLanding).toHaveCSS('isolation', 'isolate');
  await expect(page.getByRole('heading', { name: faqTitle, level: 1 })).toBeVisible();
  expect(await page.evaluate(() => performance.timeOrigin)).toBe(documentTimeOrigin);
  const stylesheetUrl = await assertLandingStylesheet(page, layoutStyle);
  await expect.poll(() => [...resources].sort()).toEqual([
    faqPath + '?landing-probe=1',
    faqPath.slice(0, faqPath.lastIndexOf('/')) + '/relative-proof.svg',
  ].sort());
  expect(await page.locator('style[data-fly-landing-styles="true"]').count()).toBe(0);
  expect(await enforcedCspViolations(page)).toEqual([]);

  // A fresh document must rotate its nonce and preserve the same visual layout.
  const reloaded = await page.reload({ waitUntil: 'load' });
  const nextNonce = assertStrictDocumentPolicy(reloaded);
  expect(nextNonce === documentNonce).toBe(false);
  // Production RSC streaming can retain a hidden copy; assert the one
  // actually rendered to the customer, never a positional first match.
  await expect(topicMarker).toHaveCount(1);
  await expect(topicMarker).toHaveCSS('color', 'rgb(20, 30, 40)');
  await expect(visibleLanding).toHaveCSS('contain', 'layout style');
  await expect(visibleLanding).toHaveCSS('isolation', 'isolate');
  expect(await assertLandingStylesheet(page, layoutStyle)).toBe(stylesheetUrl);
  expect(await page.locator('style[data-fly-landing-styles="true"]').count()).toBe(0);
  expect(await enforcedCspViolations(page)).toEqual([]);
});

test('production CSP refuses unnonced inline script, style element and style attribute', async ({ page }) => {
  test.skip(process.env.FLY_HOST_NEXT_MODE === 'dev', 'requires the enforced production policy');
  await observeCsp(page);
  // Test a parser-inserted inline script, not script injection from a trusted
  // JS execution context: strict-dynamic intentionally permits trusted scripts
  // to load dependencies. Preserve the actual server's policy exactly and
  // change only the test document's markup, not the application or its headers.
  let originalPolicy: string | undefined;
  await page.route('**/en/pages/smoke', async (route) => {
    const upstream = await route.fetch();
    expect(upstream.status()).toBe(200);
    const headers = { ...upstream.headers() };
    originalPolicy = headers['content-security-policy'];
    const html = await upstream.text();
    expect(html).toContain('</head>');
    const script = '<script data-rustok-csp-probe="true">document.documentElement.setAttribute("data-csp-probe-executed", "true")</script>';
    const body = html.replace('</head>', script + '</head>');
    // The replacement body is decoded and has a different byte count.
    delete headers['content-length'];
    delete headers['content-encoding'];
    await route.fulfill({ response: upstream, headers, body });
  }, { times: 1 });
  const response = await page.goto('/en/pages/smoke', { waitUntil: 'load' });
  assertStrictDocumentPolicy(response);
  expect(Boolean(originalPolicy) && response?.headers()['content-security-policy'] === originalPolicy).toBe(true);
  await expect(page.locator('script[data-rustok-csp-probe="true"]')).toHaveCount(1);
  await expect(page.locator('html')).not.toHaveAttribute('data-csp-probe-executed', 'true');
  await expect(page.getByTestId('real-panel')).toHaveCSS('color', 'rgb(1, 2, 3)');
  await expect.poll(() => enforcedCspViolations(page)).toEqual(['script-src-elem']);

  // Insert the two harmless style probes through DOM APIs. The actual
  // response policy must reject both without breaking the published CSS.
  await page.evaluate(() => {
    const probe = document.createElement('div');
    probe.id = 'csp-refusal-probe';
    probe.textContent = 'CSP probe';
    document.body.append(probe);
    probe.setAttribute('style', 'color: rgb(111, 222, 123)');

    const style = document.createElement('style');
    style.textContent = '#csp-refusal-probe { background-color: rgb(222, 111, 123); }';
    document.head.append(style);
  });

  await expect.poll(() => enforcedCspViolations(page)).toEqual(expect.arrayContaining([
    'script-src-elem', 'style-src-elem', 'style-src-attr',
  ]));
  const probe = page.locator('#csp-refusal-probe');
  await expect(probe).toBeVisible();
  await expect(page.locator('html')).not.toHaveAttribute('data-csp-probe-executed', 'true');
  await expect(probe).not.toHaveCSS('color', 'rgb(111, 222, 123)');
  await expect(probe).not.toHaveCSS('background-color', 'rgb(222, 111, 123)');
});

test('production CSP stylesheet route fences publication and rejects spoofed ingress', async ({ page, request }) => {
  test.skip(process.env.FLY_HOST_NEXT_MODE === 'dev', 'requires the enforced production policy');
  await page.goto('/en/pages/smoke');
  const href = await assertLandingStylesheet(page, page.locator('link[data-fly-landing-styles="true"]'));
  const headers = { accept: 'text/css', 'sec-fetch-dest': 'style' };
  const current = await request.get(href, { headers });
  expect(current.status()).toBe(200);
  expect(current.headers()['content-type']).toContain('text/css');
  expect(current.headers()['cache-control']).toContain('no-store');
  expect(current.headers()['x-content-type-options']).toBe('nosniff');
  expect(current.headers()['cross-origin-resource-policy']).toBe('same-origin');
  expect(await current.text()).toContain('@scope (.fly-page-container[data-fly-landing-scope=');
  for (const [key, val] of [
    ['artifact_hash', '0'.repeat(64)],
    ['artifact_locale', 'ru'],
    ['slug', 'withdrawn'],
    ['slug', 'missing'],
  ]) {
    const stale = new URL(href);
    stale.searchParams.set(key, val);
    expect((await request.get(stale.href, { headers })).status()).toBe(404);
  }
  const duplicate = new URL(href);
  duplicate.searchParams.append('locale', 'ru');
  expect((await request.get(duplicate.href, { headers })).status()).toBe(400);
  const direct = new URL(href);
  direct.pathname = '/published-landing.css';
  expect((await request.get(direct.href, { headers: {
    ...headers, 'x-rustok-landing-css-document-path': '/en/pages/smoke',
  } })).status()).toBe(404);
  const category = new URL('/en/products', href);
  category.search = new URLSearchParams({
    rustok_landing_css: 'category', locale: 'en', artifact_locale: 'en',
    artifact_hash: createHash('sha256').update('category-en').digest('hex'),
  }).toString();
  const categoryStylesheet = await request.get(category.href, { headers });
  expect(categoryStylesheet.status()).toBe(200);
  expect(await categoryStylesheet.text()).toContain('.category-proof');
});

test('assigned site root renders the exact locale published landing and scoped CSS', async ({ page }) => {
  for (const [locale, title, blog, forum] of [
    ['en', 'Published RusToK site demo', 'Read the blog', 'Visit the forum'],
    ['ru', 'Опубликованная витрина RusToK', 'Читать блог', 'Перейти на форум'],
  ]) {
    const response = await page.goto(`/${locale}`, { waitUntil: 'domcontentloaded' });
    expect(response?.status()).toBe(200);
    const landing = page.getByTestId('published-site-home');
    await expect(landing).toBeVisible();
    await expect(landing.getByRole('heading', { name: title, exact: true })).toBeVisible();
    await expect(landing).toHaveCSS('color', 'rgb(10, 20, 30)');
    await expect(page.locator('[data-fly-page-body="true"]')).toHaveAttribute('lang', locale);
    await expect(landing.getByRole('link', { name: blog })).toHaveAttribute('href', `/${locale}/modules/blog`);
    await expect(landing.getByRole('link', { name: forum })).toHaveAttribute('href', `/${locale}/modules/forum`);
    const stylesheet = page.locator('link[data-fly-landing-styles="true"]');
    await assertLandingStylesheet(page, stylesheet);
    assertStrictDocumentPolicy(response);
  }
});

test('Blog composes the published Page Builder homepage and the owner archive', async ({ page }) => {
  const homepage = await page.goto('/en', { waitUntil: 'domcontentloaded' });
  expect(homepage?.status()).toBe(200);
  await page.getByTestId('published-site-home').getByRole('link', { name: 'Read the blog' }).click();
  await expect(page).toHaveURL(/\/en\/blog$/);
  // Production streaming may include a second, hidden copy of the landing.
  const published = page.getByRole('heading', { name: 'Published Blog smoke homepage', exact: true });
  await expect(published).toBeVisible();
  const blogLanding = page.locator('.fly-page-container:visible').filter({ has: published });
  await expect(blogLanding).toHaveCSS('contain', 'layout style');
  await expect(blogLanding.locator('link[data-fly-landing-styles="true"]')).toHaveCount(0);
  const archive = page.getByRole('link', { name: 'Browse the smoke archive', exact: true });
  await expect(archive).toHaveAttribute('href', '/en/blog?view=archive');
  await archive.click();
  await expect(page).toHaveURL(/\/en\/blog\?view=archive$/);
  await expect(page.getByRole('heading', { name: 'Stories & Announcements', exact: true })).toBeVisible();
  await expect(published).toHaveCount(0);
  const article = page.getByRole('heading', { name: englishArticle, exact: true });
  await expect(article).toBeVisible();
  // Shared authored entry preserves archive/filter queries across owner redirect.
  const archiveResponse = await page.goto('/en/modules/blog?view=archive', { waitUntil: 'domcontentloaded' });
  const archiveNonce = archiveResponse?.headers()['content-security-policy']?.match(/'nonce-([^']+)'/)?.[1];
  expect(Boolean(archiveNonce), 'initial archive document has CSP nonce').toBe(true);
  const archiveTimeOrigin = await page.evaluate(() => performance.timeOrigin);
  await expect(page).toHaveURL(/\/en\/blog\?view=archive$/);
  await expect(article).toBeVisible();
  const articleLink = article.getByRole('link', { name: englishArticle });
  await expect(articleLink).toHaveAttribute('href', '/en/blog/welcome-to-rustok');
  await articleLink.click();
  await expect(page).toHaveURL(/\/en\/blog\/welcome-to-rustok$/);
  await expect(page.getByRole('heading', { name: englishArticle, level: 1 })).toBeVisible();
  await expect(page.locator('#article-body [data-richtext]')).toHaveAttribute('lang', 'en');
  await expect(page.locator('#article-body')).toContainText('RusToK is a universal modular platform built on Rust and Tokio.');
  expect(await page.evaluate(() => performance.timeOrigin)).toBe(archiveTimeOrigin);
  // Playwright text locators intentionally exclude script text. Inspect the
  // inert JSON-LD nodes directly and compare only the boolean nonce result.
  await expect.poll(() => page.locator('script[type="application/ld+json"]').evaluateAll((elements, expected) => {
    const articles = elements.filter(element => {
      try {
        const payload = JSON.parse(element.textContent ?? '');
        return payload['@type'] === 'BlogPosting' && payload.headline === expected.headline;
      } catch {
        return false;
      }
    });
    return {
      count: articles.length,
      documentNonce: articles.length === 1 && (articles[0] as HTMLScriptElement).nonce === expected.nonce,
    };
  }, { headline: englishArticle, nonce: archiveNonce })).toEqual({ count: 1, documentNonce: true });
});

test('shared demo links lead to the live Forum owner feed', async ({ page }) => {
  const homepage = await page.goto('/en', { waitUntil: 'domcontentloaded' });
  expect(homepage?.status()).toBe(200);
  await page.getByTestId('published-site-home').getByRole('link', { name: 'Visit the forum' }).click();
  await expect(page).toHaveURL(/\/en\/modules\/forum$/);
  const topic = page.getByRole('link', { name: faqTitle, exact: true });
  await expect(topic).toBeVisible();
  // The owner fell back to Russian content: an English feed must link to the
  // admitted Russian canonical route, never a requested-locale UUID path.
  await expect(topic).toHaveAttribute('href', faqPath);
  await expect(page.getByRole('heading', { name: 'Smoke Forum layout', level: 1 })).toBeVisible();
});

test('shared demo links retain the Russian document locale with English browser preferences', async ({ page }) => {
  await page.context().clearCookies();
  await page.setExtraHTTPHeaders({ 'Accept-Language': 'en-US,en;q=0.9' });
  const home = await page.goto('/ru', { waitUntil: 'domcontentloaded' });
  expect(home?.status()).toBe(200);
  await page.getByTestId('published-site-home').getByRole('link', { name: 'Читать блог' }).click();
  await expect(page).toHaveURL(/\/ru\/blog$/);
  await expect(page.getByRole('heading', { name: 'Published Blog smoke homepage', exact: true })).toBeVisible();
  await page.getByRole('link', { name: 'Browse the smoke archive', exact: true }).click();
  const article = page.getByRole('link', { name: russianArticle, exact: true });
  await expect(article).toHaveAttribute('href', '/ru/blog/welcome-to-rustok');
  await article.click();
  await expect(page).toHaveURL(/\/ru\/blog\/welcome-to-rustok$/);
  await expect(page.getByRole('heading', { name: russianArticle, level: 1 })).toBeVisible();
  await expect(page.locator('#article-body [data-richtext]')).toHaveAttribute('lang', 'ru');
  await expect(page.locator('#article-body')).toContainText('универсальная модульная платформа на Rust и Tokio');

  await page.goto('/ru', { waitUntil: 'domcontentloaded' });
  await page.getByTestId('published-site-home').getByRole('link', { name: 'Перейти на форум' }).click();
  await expect(page).toHaveURL(/\/ru\/modules\/forum$/);
  await expect(page.getByRole('link', { name: faqTitle, exact: true })).toHaveAttribute('href', faqPath);
});

test('shared demo links open the canonical Forum FAQ and its accepted reply', async ({ page }) => {
  const home = await page.goto('/ru', { waitUntil: 'domcontentloaded' });
  expect(home?.status()).toBe(200);
  await page.getByTestId('published-site-home').getByRole('link', { name: 'Перейти на форум' }).click();
  await expect(page).toHaveURL(/\/ru\/modules\/forum$/);
  const faq = page.getByRole('link', { name: faqTitle, exact: true });
  await expect(faq).toHaveAttribute('href', faqPath);
  const forumLanding = page.locator('[data-rustok-forum-layout-host] .fly-page-container:visible');
  await expect(forumLanding).toHaveCount(1);
  await expect(forumLanding).toHaveCSS('contain', 'layout style');
  await expect(forumLanding.locator('link[data-fly-landing-styles="true"]')).toHaveCount(0);
  const documentNonce = await page.locator('script[nonce]').first().evaluate(element => (element as HTMLScriptElement).nonce);
  expect(Boolean(documentNonce), 'initial Forum document has CSP nonce').toBe(true);
  const documentTimeOrigin = await page.evaluate(() => performance.timeOrigin);
  await faq.click();
  await expect(page).toHaveURL(new RegExp(faqPath + '$'));
  expect(await page.evaluate(() => performance.timeOrigin)).toBe(documentTimeOrigin);
  const topicStyle = page.locator('[data-rustok-forum-layout-host] .fly-page-container:visible > link[data-fly-landing-styles="true"]');
  await assertLandingStylesheet(page, topicStyle);
  expect(await page.locator('script[nonce]').first().evaluate(element => (element as HTMLScriptElement).nonce) === documentNonce).toBe(true);
  await expect(page.getByTestId('topic-layout-marker')).toHaveCSS('color', 'rgb(20, 30, 40)');
  await expect(page.getByRole('heading', { name: faqTitle, level: 1 })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Smoke Forum topic layout' })).toBeHidden();
  await expect(page.locator('[data-forum-quote-body]:visible').filter({
    hasText: 'В этом топике собраны ответы на типовые вопросы',
  })).toBeVisible();
  const reply = page.locator(`#forum-reply-${acceptedReplyId}:visible`);
  await expect(reply.getByText('Принятый ответ', { exact: true })).toBeVisible();
  await expect(reply.locator('[data-richtext]')).toHaveAttribute('lang', 'ru');
  await expect(reply).toContainText('Стандартный профиль scripts/dev-start.sh');
  // An authored fragment still cannot address a host-owned reply.
  await page.getByTestId('authored-reply-fragment').click();
  await expect(page).toHaveURL(new RegExp(faqPath + '$'));
  const solutionLink = page.getByRole('link', { name: 'К принятому ответу', exact: true });
  await expect(solutionLink).toHaveAttribute('href', `#forum-reply-${acceptedReplyId}`);
  await solutionLink.click();
  await expect(page).toHaveURL(new RegExp('#forum-reply-' + acceptedReplyId + '$'));
  // A Fly action on the authored parent must not toggle the layout when
  // the live Forum solution link handles its own native navigation.
  await expect(page.getByTestId('topic-layout-marker')).toBeVisible();
});

test('Forum heading fallback is visible until its matching owner heading renders', async ({ page }) => {
  const nextCss = await readFile(resolve(process.cwd(),
    'packages/rustok-pages/src/components/landing-host.css'), 'utf8');
  const nativeSource = await readFile(resolve(process.cwd(),
    '../../crates/modules/rustok-page-builder/storefront/src/lib.rs'), 'utf8');
  // Read the actual package stylesheet and Rust-owned CSS, not a copied selector.
  const nativeCss = nativeSource.match(/const FORUM_HEADING_CSS: &str = "([^"]+)";/)?.[1] ?? '';
  for (const [css, markup] of [
    [nextCss, '<div data-rustok-forum-layout-host><div><div class="fly-page-container"><div data-fly-page-body>BODY</div></div></div><div id="owner"></div></div>'],
    [nativeCss, '<section data-rustok-published-forum><div data-fly-page-body>BODY</div><div id="owner"></div></section>'],
  ]) {
    expect(css).toContain('data-rustok-forum-heading-fallback');
    await page.setContent('<style>' + css + '</style>' + markup.replace('BODY',
      '<h1 data-rustok-forum-heading-fallback="home-v1">Forum index</h1>' +
      '<h1 data-rustok-forum-heading-fallback="category-v1">Category fallback</h1>' +
      '<h1 data-rustok-forum-heading-fallback="topic-v1">Topic fallback</h1>' +
      '<h1>Authored title</h1>') +
      '<div data-fly-page-body><h1 data-rustok-forum-heading-fallback="category-v1">Standalone page</h1></div>');
    const category = page.getByText('Category fallback', { exact: true });
    const topic = page.getByText('Topic fallback', { exact: true });
    await expect(category).toBeVisible();
    await expect(topic).toBeVisible();
    await page.locator('#owner').evaluate(node => {
      node.innerHTML = '<h1 data-rustok-forum-live-heading="category-v1">Live category</h1>';
    });
    await expect(category).toBeHidden();
    await expect(topic).toBeVisible();
    await expect(page.getByRole('heading', { name: 'Live category' })).toBeVisible();
    await expect(page.getByRole('heading', { name: 'Forum index' })).toBeVisible();
    await expect(page.getByRole('heading', { name: 'Authored title' })).toBeVisible();
    await expect(page.getByRole('heading', { name: 'Standalone page' })).toBeVisible();
    await page.locator('#owner').evaluate(node => {
      node.innerHTML = '<h1 data-rustok-forum-live-heading="topic-v1">Live topic</h1>';
    });
    await expect(category).toBeVisible();
    await expect(topic).toBeHidden();
    await page.locator('#owner').evaluate(node => node.replaceChildren());
    await expect(topic).toBeVisible();
  }
});

test('production Next host hydrates a landing and hands purchase to Product for confirmation', async ({ page, request, baseURL }) => {
  expect((await request.post(`${api}/__reset`)).ok()).toBe(true);
  const readState = async () => (await (await request.get(`${api}/__state`)).json()) as MockState;
  const errors: string[] = [];
  const browserGraphqlOrigins: string[] = [];
  page.on('pageerror', (error) => errors.push(error.stack || error.message));
  page.on('console', (message) => {
    if (message.type() === 'error') errors.push(message.text());
  });
  page.on('request', (browserRequest) => {
    const url = new URL(browserRequest.url());
    if (url.pathname === '/api/graphql') browserGraphqlOrigins.push(url.origin);
  });

  const response = await request.get(`${baseURL}/en/pages/smoke`);
  expect(response.status()).toBe(200);
  expect(await response.text()).toContain('data-testid="real-landing"');

  await page.goto('/en/pages/smoke', { waitUntil: 'domcontentloaded' });
  // The attribute is written by the mounted bridge, so this also waits for hydration.
  await expect(page.getByTestId('real-count')).toHaveAttribute('aria-busy', 'false');
  await expect(page.getByTestId('real-count')).toHaveText('0');
  const panel = page.getByTestId('real-panel');
  await expect(panel).toHaveCSS('color', 'rgb(1, 2, 3)');
  await page.getByTestId('real-toggle').click();
  await expect(panel).toBeHidden();
  await page.getByTestId('real-toggle').click();
  await expect(panel).toBeVisible();

  await page.getByTestId('real-cart').click();
  await expect(page.getByRole('dialog')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await page.getByTestId('real-buy').click();
  await page.waitForURL(/\/en\/products\/cup\?/);
  const query = new URL(page.url()).searchParams;
  expect(query.get('variant_id')).toBe(variantId);
  expect(query.get('quantity')).toBe('2');
  expect(query.get('currency')).toBe('AED');
  await expect(page.getByRole('heading', { name: 'Smoke Cup' })).toBeVisible();
  await expect(page.getByText('10.00 AED', { exact: true })).toBeVisible();
  const buy = page.getByRole('button', { name: 'Add to Cart', exact: true });
  await expect(buy).toBeEnabled();

  const before = await readState();
  expect(before.requests.some(({ op }) => op === 'CreateStorefrontCart' || op === 'AddStorefrontCartLineItem')).toBe(false);
  expect(before.requests.some(({ op, variables }) => op === 'StorefrontProductPricing' &&
    variables?.quantity === 2 && variables.currencyCode === 'AED')).toBe(true);
  await buy.click();
  await expect(page.getByRole('dialog')).toBeVisible();
  await expect(page.getByRole('dialog').getByText('Cup', { exact: true })).toBeVisible();
  const after = await readState();
  expect(after.requests.filter(({ op }) => op === 'CreateStorefrontCart')).toHaveLength(1);
  const adds = after.requests.filter(({ op }) => op === 'AddStorefrontCartLineItem');
  expect(adds).toHaveLength(1);
  expect(adds[0].variables?.input).toMatchObject({ variantId, quantity: 2 });
  expect(adds[0].tenant).toBe('fly-host-test');
  expect(browserGraphqlOrigins.length).toBeGreaterThan(0);
  expect(browserGraphqlOrigins.every((origin) => origin === baseURL)).toBe(true);

  await page.keyboard.press('Escape');
  await page.goBack({ waitUntil: 'domcontentloaded' });
  await page.waitForURL(/\/en\/pages\/smoke$/);
  await expect(page.getByTestId('real-count')).toHaveText('2');
  expect(errors).toEqual([]);
});
