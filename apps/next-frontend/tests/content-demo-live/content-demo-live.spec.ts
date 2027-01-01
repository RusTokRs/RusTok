/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { expect, test, type Locator, type Page } from '@playwright/test';

const localeCases = [
  {
    locale: 'en',
    hero: 'One platform. Many solutions.',
    cleanHero: 'Storefront skeleton that is easy to customize',
    blogLink: 'Read the blog',
    forumLink: 'Visit the forum',
    articleTitle: 'Welcome to RusToK: a universal modular platform',
    articleBody: 'RusToK is a universal modular platform built on Rust and Tokio.',
    emptyBlog: 'No articles found',
    emptyForum: 'No topics yet',
    solutionLink: 'Go to accepted answer',
  },
  {
    locale: 'ru',
    hero: 'Одна платформа. Множество решений.',
    cleanHero: 'Скелет витрины, который легко кастомизировать',
    blogLink: 'Читать блог',
    forumLink: 'Обсудить на форуме',
    articleTitle: 'Добро пожаловать в RusToK: универсальная модульная платформа',
    articleBody: 'RusToK — универсальная модульная платформа на Rust и Tokio.',
    emptyBlog: 'Нет опубликованных статей',
    emptyForum: 'Тем пока нет',
    solutionLink: 'К принятому ответу',
  },
] as const;

const faqTitle = 'Часто задаваемые вопросы (FAQ) по первому запуску сервера';

function installedOrigin(name: string): string {
  const value = process.env[name];
  if (!value) throw new Error(`Set ${name} to an already running Next storefront origin`);
  const url = new URL(value);
  if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password ||
      url.pathname !== '/' || url.search || url.hash) {
    throw new Error(`${name} must be an HTTP(S) origin without credentials or a path`);
  }
  return url.origin;
}

function installedPair() {
  const demo = installedOrigin('RUSTOK_CONTENT_DEMO_ON_URL');
  const clean = installedOrigin('RUSTOK_CONTENT_DEMO_OFF_URL');
  if (demo === clean) throw new Error('Demo-on and demo-off must be separate storefront origins');
  return { demo, clean };
}

async function openPage(page: Page, origin: string, path: string) {
  const response = await page.goto(new URL(path, origin).href, { waitUntil: 'domcontentloaded' });
  expect(response?.status()).toBe(200);
  expect(new URL(page.url()).origin).toBe(origin);
  await expect(page.locator('script[src*="/_next/static/"]').first()).toBeAttached();
  return response;
}

async function readLink(page: Page, link: Locator, origin: string): Promise<URL> {
  await expect(link).toBeVisible();
  const href = await link.getAttribute('href');
  expect(href, 'user-visible link must have a destination').toBeTruthy();
  const url = new URL(href!, page.url());
  expect(url.origin, 'owner links stay on the selected storefront').toBe(origin);
  return url;
}

// These are the fresh default Content tenant routes, not arbitrary customized sites.
// Use the actual emitted detail links and allocated reply identity; no fixture UUIDs.
for (const copy of localeCases) {
  test(`installed demo-on: ${copy.locale} home, article and accepted Forum reply`, async ({ page }) => {
    const { demo } = installedPair();
    const response = await openPage(page, demo, `/${copy.locale}`);
    const home = page.locator('[data-fly-page-body="true"]');
    await expect(home).toHaveAttribute('lang', copy.locale);
    await expect(home.getByRole('heading', { name: copy.hero, level: 1, exact: true })).toBeVisible();
    const nonce = response?.headers()['content-security-policy']?.match(/'nonce-([^']+)'/)?.[1];
    expect(Boolean(nonce), 'production document has a CSP nonce').toBe(true);
    const style = page.locator('main .fly-page-container > link[data-fly-landing-styles="true"]');
    await expect.poll(() => style.evaluate((element) => {
      const node = element as HTMLLinkElement;
      const url = new URL(node.href);
      return Boolean(node.sheet) && url.origin === location.origin && url.pathname === location.pathname;
    }), { message: 'published landing stylesheet is active at the same document path' }).toBe(true);

    const blog = home.getByRole('link', { name: copy.blogLink, exact: true }).first();
    const blogUrl = await readLink(page, blog, demo);
    expect(blogUrl.pathname).toBe(`/${copy.locale}/modules/blog`);
    await blog.click();
    await expect(page).toHaveURL(new URL(`/${copy.locale}/blog`, demo).href);

    // Explicit owner archive view also works when the Blog section home is a published landing.
    await openPage(page, demo, `/${copy.locale}/blog?view=archive`);
    const article = page.getByRole('heading', { name: copy.articleTitle, exact: true }).getByRole('link');
    const articleUrl = await readLink(page, article, demo);
    expect(articleUrl.pathname).toBe(`/${copy.locale}/blog/welcome-to-rustok`);
    await article.click();
    await expect(page).toHaveURL(articleUrl.href);
    await expect(page.getByRole('heading', { name: copy.articleTitle, level: 1, exact: true })).toBeVisible();
    await expect(page.locator('#article-body [data-richtext]')).toHaveAttribute('lang', copy.locale);
    await expect(page.locator('#article-body')).toContainText(copy.articleBody);

    await openPage(page, demo, `/${copy.locale}`);
    const forum = home.getByRole('link', { name: copy.forumLink, exact: true }).first();
    const forumUrl = await readLink(page, forum, demo);
    expect(forumUrl.pathname).toBe(`/${copy.locale}/modules/forum`);
    await forum.click();
    await expect(page).toHaveURL(forumUrl.href);

    const topic = page.getByRole('link', { name: faqTitle, exact: true });
    const topicUrl = await readLink(page, topic, demo);
    // The seed Forum topic is Russian; even the English feed links to its canonical locale.
    expect(topicUrl.pathname).toMatch(/^\/ru\/forum\/t\/[^/]+\/first-run-faq$/);
    const solution = page.getByRole('link', { name: copy.solutionLink, exact: true })
      .and(page.locator('a[href*="/first-run-faq?"][href*="reply="]'));
    const solutionUrl = await readLink(page, solution, demo);
    expect(solutionUrl.pathname).toBe(topicUrl.pathname);
    const replyId = solutionUrl.searchParams.get('reply');
    expect(replyId).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i);
    await solution.click();
    await expect(page).toHaveURL(solutionUrl.href);
    await expect(page.getByRole('heading', { name: faqTitle, level: 1, exact: true })).toBeVisible();
    await expect(page.locator('[data-forum-quote-body]:visible').filter({
      hasText: 'В этом топике собраны ответы на типовые вопросы',
    })).toBeVisible();
    const reply = page.locator(`#forum-reply-${replyId}:visible`);
    await expect(reply.getByText('Принятый ответ', { exact: true })).toBeVisible();
    await expect(reply.locator('[data-richtext]')).toHaveAttribute('lang', 'ru');
    await expect(reply).toContainText('Стандартный профиль scripts/dev-start.sh использует один сервер');
  });

  test(`installed demo-off: ${copy.locale} empty Content routes remain usable`, async ({ page }) => {
    const { clean } = installedPair();
    await openPage(page, clean, `/${copy.locale}`);
    await expect(page.locator('[data-fly-page-body="true"]')).toHaveCount(0);
    await expect(page.getByRole('heading', { name: copy.cleanHero, level: 1, exact: true })).toBeVisible();

    await openPage(page, clean, `/${copy.locale}/blog?view=archive`);
    await expect(page.getByText(copy.emptyBlog, { exact: true })).toBeVisible();
    await expect(page.getByRole('heading', { name: copy.articleTitle, exact: true })).toHaveCount(0);

    await openPage(page, clean, `/${copy.locale}/modules/forum`);
    await expect(page.getByRole('heading', { name: copy.emptyForum, exact: true })).toBeVisible();
    await expect(page.getByRole('link', { name: faqTitle, exact: true })).toHaveCount(0);
  });
}
