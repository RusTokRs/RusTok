import { randomUUID } from 'node:crypto';
import {
  expect,
  test as base,
  type APIRequestContext,
  type Page
} from '@playwright/test';
import {
  blogArticles,
  blogCategories,
  pilotLocales
} from './fixtures/blog-pilot';

// The shopper browses anonymously while the operator keeps the language settings
// open in a separate browser session, as they would during a storefront review.
const test = base.extend<{ adminPage: Page }>({
  adminPage: async ({ browser, baseURL }, use) => {
    const adminPage = await browser.newPage({ baseURL });
    try {
      await use(adminPage);
    } finally {
      await adminPage.close();
    }
  }
});

type Category = { id: string; name: string; effectiveLocale: string };
type Post = {
  id: string;
  version: number;
  title: string;
  effectiveLocale: string;
  categoryId: string;
  contentPlainText: string;
  availableLocales: string[];
};
const bodyDocument = (text: string) => ({
  type: 'doc',
  content: [{ type: 'paragraph', content: [{ type: 'text', text }] }]
});

async function graphql<T>(
  request: APIRequestContext,
  query: string,
  variables = {},
  token?: string,
  locale?: string
) {
  const headers: Record<string, string> = {};
  if (token) headers.authorization = `Bearer ${token}`;
  if (locale) headers['accept-language'] = locale;
  const response = await request.post('/api/graphql', {
    headers,
    data: { query, variables }
  });
  expect(response.status(), 'Blog GraphQL HTTP status').toBe(200);
  const payload = (await response.json()) as {
    data?: T;
    errors?: { message: string }[];
  };
  expect(payload.errors ?? [], 'Blog GraphQL errors').toEqual([]);
  expect(payload.data).toBeDefined();
  return payload.data!;
}

test('published Blog block shows the same articles and category names in EN, RU and FR', async ({
  request,
  page,
  adminPage,
  baseURL
}) => {
  test.skip(
    process.env.RUSTOK_BROWSER_MUTATIONS !== '1',
    'Requires an explicitly opted-in, disposable browser database.'
  );
  test.setTimeout(180_000);
  expect(
    baseURL && new URL(baseURL).hostname,
    'Only mutate a loopback test host'
  ).toBe('127.0.0.1');
  expect(process.env.RUSTOK_BROWSER_TENANT_SLUG ?? 'default').toBe('default');
  const email = process.env.SUPERADMIN_EMAIL;
  const password = process.env.SUPERADMIN_PASSWORD;
  if (!email?.endsWith('@example.invalid') || !password)
    throw new Error('Dedicated fixture credentials are required');
  const login = await request.post('/api/auth/login', {
    data: { email, password }
  });
  expect(login.status(), 'Fixture login').toBe(200);
  const { access_token: token } = (await login.json()) as {
    access_token: string;
  };
  expect(Boolean(token), 'Fixture access token was issued').toBe(true);
  const readTenant = async () =>
    (
      await graphql<{
        currentTenant: {
          name: string;
          siteLanguageSelection: { enabledLanguages: { locale: string }[] };
        };
      }>(
        request,
        '{ currentTenant { name siteLanguageSelection { enabledLanguages { locale } } } }',
        {},
        token
      )
    ).currentTenant;
  const tenant = await readTenant();
  expect(tenant.name, 'Only mutate the workflow-owned fixture tenant').toBe(
    'Browser Smoke'
  );

  await adminPage.goto('/admin/login');
  await adminPage.locator('#signin-tenant').fill('default');
  await adminPage.locator('#signin-email').fill(email);
  await adminPage.locator('#signin-password').fill(password);
  await adminPage.locator('form button[type=submit]').click();
  await expect(adminPage).toHaveURL(/\/admin\/dashboard(?:\?|$)/);
  await adminPage.goto('/admin/modules/tenant');
  const panel = adminPage
    .getByRole('heading', { name: 'Tenant languages', exact: true, level: 2 })
    .locator('xpath=ancestor::section[1]');
  await expect(panel).toBeVisible();

  if (
    !tenant.siteLanguageSelection.enabledLanguages.some(
      ({ locale }) => locale === 'fr'
    )
  ) {
    const restore = panel
      .locator('[data-site-locale="fr"]')
      .getByRole('button', { name: 'Enable', exact: true });
    if (await restore.isVisible()) {
      await restore.click();
    } else {
      await panel
        .getByRole('textbox', { name: 'Language code', exact: true })
        .fill('fr');
      await panel
        .getByRole('textbox', { name: 'Name', exact: true })
        .fill('French');
      await panel
        .getByRole('textbox', { name: 'Name in this language', exact: true })
        .fill('Français');
      await panel
        .getByRole('button', { name: 'Add language', exact: true })
        .click();
    }
  }
  await expect
    .poll(async () =>
      (await readTenant()).siteLanguageSelection.enabledLanguages.map(
        ({ locale }) => locale
      )
    )
    .toEqual(expect.arrayContaining(pilotLocales));

  const { enabledModules } = await graphql<{ enabledModules: string[] }>(
    request,
    '{ enabledModules(limit:100) }',
    {},
    token
  );
  for (const slug of [
    'content',
    'events',
    'taxonomy',
    'channel',
    'blog'
  ].filter((slug) => !enabledModules.includes(slug))) {
    const { toggleModule } = await graphql<{
      toggleModule: { enabled: boolean };
    }>(
      request,
      'mutation($slug:String!,$key:UUID!) { toggleModule(moduleSlug:$slug,enabled:true,expectedRevision:0,idempotencyKey:$key) { enabled } }',
      { slug, key: randomUUID() },
      token
    );
    expect(
      toggleModule.enabled,
      `Enable ${slug} on the disposable fixture`
    ).toBe(true);
  }

  const tag = randomUUID().slice(0, 8);
  const categories = new Map<string, string>();
  await test.step('save three translated categories under three shared owner IDs', async () => {
    for (const category of blogCategories) {
      const slug = `smoke-${category.key}-${tag}`;
      const { createBlogCategory: id } = await graphql<{
        createBlogCategory: string;
      }>(
        request,
        'mutation($input:CreateBlogCategoryInput!) { createBlogCategory(input:$input) }',
        { input: { locale: 'en', name: category.names.en, slug } },
        token
      );
      categories.set(category.key, id);
      for (const locale of ['ru', 'fr'] as const) {
        const { updateBlogCategory } = await graphql<{
          updateBlogCategory: Category;
        }>(
          request,
          'mutation($id:UUID!,$input:UpdateBlogCategoryInput!) { updateBlogCategory(id:$id,input:$input) { id name effectiveLocale } }',
          {
            id,
            input: {
              locale,
              name: category.names[locale],
              slug: `${slug}-${locale}`
            }
          },
          token
        );
        expect(updateBlogCategory).toMatchObject({
          id,
          name: category.names[locale],
          effectiveLocale: locale
        });
      }
    }
  });

  const published = new Map<string, { id: string; slug: string }>();
  const postQuery =
    'query($id:UUID!,$locale:String!) { post(id:$id,locale:$locale) { id version title effectiveLocale categoryId availableLocales contentPlainText } }';
  await test.step('publish two articles, each with a single ID and three translated versions', async () => {
    for (const article of blogArticles) {
      const slug = `smoke-${article.key}-${tag}`;
      const categoryId = categories.get(article.category);
      const { createPost: id } = await graphql<{ createPost: string }>(
        request,
        'mutation($input:CreatePostInput!) { createPost(input:$input) }',
        {
          input: {
            commandId: randomUUID(),
            locale: 'en',
            title: article.copy.en.title,
            slug,
            categoryId,
            content: bodyDocument(article.copy.en.body),
            excerpt: article.copy.en.body,
            tags: [],
            publish: false
          }
        },
        token
      );
      for (const locale of ['ru', 'fr'] as const) {
        const { post } = await graphql<{ post: Post }>(
          request,
          postQuery,
          { id, locale: 'en' },
          token
        );
        const copy = article.copy[locale];
        const { updatePost } = await graphql<{ updatePost: boolean }>(
          request,
          'mutation($id:UUID!,$input:UpdatePostInput!) { updatePost(id:$id,input:$input) }',
          {
            id,
            input: {
              commandId: randomUUID(),
              version: post.version,
              locale,
              title: copy.title,
              excerpt: copy.body,
              content: bodyDocument(copy.body)
            }
          },
          token
        );
        expect(updatePost).toBe(true);
      }
      const { publishPost } = await graphql<{ publishPost: boolean }>(
        request,
        'mutation($id:UUID!) { publishPost(id:$id) }',
        { id },
        token
      );
      expect(publishPost).toBe(true);
      published.set(article.key, { id, slug });
    }
  });

  const homeHeadings = {
    en: 'RusToK Storefront',
    ru: 'Витрина RusToK',
    fr: 'Vitrine RusToK'
  };
  const switcher = page.locator('[data-storefront-language-switcher="true"]');
  await test.step('read the public content and check the home Blog slot in all three languages', async () => {
    for (const locale of pilotLocales) {
      for (const category of blogCategories) {
        const id = categories.get(category.key);
        const { blogCategory } = await graphql<{ blogCategory: Category }>(
          request,
          'query($id:UUID!,$locale:String!) { blogCategory(id:$id,locale:$locale) { id name effectiveLocale } }',
          { id, locale },
          undefined,
          locale
        );
        expect(blogCategory).toMatchObject({
          id,
          name: category.names[locale],
          effectiveLocale: locale
        });
      }
      const home = await page.goto(`/${locale}`);
      expect(home?.status()).toBe(200);
      await expect(
        page.getByRole('heading', { name: homeHeadings[locale], exact: true })
      ).toBeVisible();
      await expect(switcher).toHaveCount(1);
      await expect(switcher.locator('a[hreflang]')).toHaveCount(3);
      for (const article of blogArticles) {
        const record = published.get(article.key)!;
        const { post } = await graphql<{ post: Post }>(
          request,
          postQuery,
          { id: record.id, locale },
          undefined,
          locale
        );
        expect(post).toMatchObject({
          id: record.id,
          title: article.copy[locale].title,
          effectiveLocale: locale,
          categoryId: categories.get(article.category)
        });
        expect(post.availableLocales).toEqual(
          expect.arrayContaining(pilotLocales)
        );
        expect(post.contentPlainText).toContain(article.copy[locale].body);
        await expect(
          page.getByText(article.copy[locale].title, { exact: true }).first()
        ).toBeVisible();
      }
    }
    const feature = blogArticles[0];
    const record = published.get(feature.key)!;
    const detail = await page.goto(
      `/fr/modules/blog?slug=${encodeURIComponent(record.slug)}`
    );
    expect(detail?.status()).toBe(200);
    await expect(
      page.getByText(feature.copy.fr.body, { exact: true }).first()
    ).toBeVisible();
  });
  await test.step('keep English only and verify the whole shared storefront header loses its language menu', async () => {
    await expect(panel).toBeVisible();
    for (const locale of ['ru', 'fr'] as const) {
      const row = panel.locator(`[data-site-locale="${locale}"]`);
      await row.getByRole('button', { name: 'Disable', exact: true }).click();
      await expect(
        row.getByRole('button', { name: 'Enable', exact: true })
      ).toBeVisible();
    }
    await expect
      .poll(async () =>
        (await readTenant()).siteLanguageSelection.enabledLanguages.map(
          ({ locale }) => locale
        )
      )
      .toEqual(['en']);

    // The owner commit is visible before the outbox invalidates the storefront's
    // policy cache. Observe fresh SSR responses, not a document already rendered.
    await expect
      .poll(
        async () => {
          const home = await page.goto('/');
          expect(home?.status()).toBe(200);
          return switcher.count();
        },
        {
          message:
            'A new storefront render reflects the committed single-language policy',
          intervals: [250, 500, 1000],
          timeout: 15_000
        }
      )
      .toBe(0);

    // The enabled-language menu is absent, not merely hidden, including through a stale locale URL.
    for (const path of ['/', '/en', '/ru', '/fr', '/?lang=fr']) {
      const response = await page.goto(path);
      expect(response?.status(), path).toBe(200);
      await expect(page.locator('html')).toHaveAttribute('lang', 'en');
      await expect(
        page.getByRole('heading', { name: homeHeadings.en, exact: true })
      ).toBeVisible();
      await expect(switcher).toHaveCount(0);
      for (const article of blogArticles) {
        await expect(
          page.getByText(article.copy.en.title, { exact: true }).first()
        ).toBeVisible();
      }
    }
    const feature = blogArticles[0];
    const record = published.get(feature.key)!;
    const detail = await page.goto(
      `/fr/modules/blog?slug=${encodeURIComponent(record.slug)}`
    );
    expect(detail?.status()).toBe(200);
    await expect(page.locator('html')).toHaveAttribute('lang', 'en');
    await expect(
      page.getByText(feature.copy.en.body, { exact: true }).first()
    ).toBeVisible();
    await expect(switcher).toHaveCount(0);
  });
});
