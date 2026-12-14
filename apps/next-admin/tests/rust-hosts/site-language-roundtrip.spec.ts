import { randomUUID } from 'node:crypto';
import { expect, test, type APIRequestContext } from '@playwright/test';

type Translation = { locale: string; title: string; handle: string };
type LocaleSelection = {
  defaultLocale: string;
  enabledLanguages: { locale: string; name: string; nativeName: string }[];
};

const credentials = {
  email: process.env.SUPERADMIN_EMAIL,
  password: process.env.SUPERADMIN_PASSWORD
};
const tenantSlug = process.env.RUSTOK_BROWSER_TENANT_SLUG ?? 'default';

async function graphql<T>(
  request: APIRequestContext,
  query: string,
  variables = {},
  options: { token?: string; locale?: string } = {}
): Promise<T> {
  const headers: Record<string, string> = {};
  if (options.token) headers.authorization = `Bearer ${options.token}`;
  if (options.locale) headers['accept-language'] = options.locale;
  const response = await request.post('/api/graphql', {
    headers,
    data: { query, variables }
  });
  expect(response.status(), 'GraphQL HTTP status').toBe(200);
  const payload = (await response.json()) as {
    data?: T;
    errors?: { message: string }[];
  };
  expect(payload.errors ?? [], 'GraphQL errors').toEqual([]);
  expect(payload.data).toBeDefined();
  return payload.data!;
}

test('site languages survive reload and gate published Product translations', async ({
  page,
  request,
  baseURL
}) => {
  test.skip(
    process.env.RUSTOK_BROWSER_MUTATIONS !== '1',
    'Requires an explicitly opted-in, disposable browser database.'
  );
  test.setTimeout(120_000);
  expect(
    baseURL && new URL(baseURL).hostname,
    'Only mutate a loopback test host'
  ).toBe('127.0.0.1');
  expect(tenantSlug).toBe('default');
  const { email, password } = credentials;
  expect(
    Boolean(email?.endsWith('@example.invalid') && password),
    'Dedicated fixture credentials are required'
  ).toBe(true);
  if (!email || !password) throw new Error('Missing fixture credentials');

  const login = await request.post('/api/auth/login', {
    data: { email, password }
  });
  expect(login.status(), 'Fixture login').toBe(200);
  const { access_token: token } = (await login.json()) as {
    access_token: string;
  };
  expect(Boolean(token), 'Fixture access token was issued').toBe(true);
  const auth = { token };
  const tenantQuery =
    '{ currentTenant { id name siteLanguageSelection { defaultLocale enabledLanguages { locale name nativeName } } } }';
  const tenant = async () =>
    (
      await graphql<{
        currentTenant: {
          id: string;
          name: string;
          siteLanguageSelection: LocaleSelection;
        };
      }>(request, tenantQuery, {}, auth)
    ).currentTenant;
  const bootstrap = await tenant();
  expect(bootstrap.name, 'Only mutate the workflow-owned fixture tenant').toBe(
    'Browser Smoke'
  );
  expect(bootstrap.siteLanguageSelection.defaultLocale).toBe('en');
  expect(
    bootstrap.siteLanguageSelection.enabledLanguages
      .map(({ locale }) => locale)
      .sort()
  ).toEqual(['en', 'ru']);

  await page.goto('/admin/login');
  await page.locator('#signin-tenant').fill(tenantSlug);
  await page.locator('#signin-email').fill(email);
  await page.locator('#signin-password').fill(password);
  await page.locator('form button[type=submit]').click();
  await expect(page).toHaveURL(/\/admin\/dashboard(?:\?|$)/);
  await page.goto('/admin/modules/tenant');
  const panel = page.locator('section').filter({
    has: page.getByRole('heading', { name: 'Tenant languages', exact: true })
  });
  const localeRow = (code: string) =>
    panel.locator(`[data-site-locale="${code}"]`);
  const rowButton = (code: string, name: string) =>
    localeRow(code).getByRole('button', { name, exact: true });
  const codeField = panel.getByRole('textbox', {
    name: 'Language code',
    exact: true
  });
  const nameField = panel.getByRole('textbox', { name: 'Name', exact: true });
  const nativeNameField = panel.getByRole('textbox', {
    name: 'Name in this language',
    exact: true
  });

  await test.step('enable French once in Tenant admin; rename it and verify persistence', async () => {
    await expect(localeRow('en')).toBeVisible();
    await expect(localeRow('ru')).toBeVisible();
    await expect(rowButton('en', 'Disable')).toHaveCount(0);
    await codeField.fill('fr');
    await nameField.fill('French');
    await nativeNameField.fill('Français');
    const replaceRoute = '**/api/fn/tenant/languages/replace';
    let originalBody: string | null = null;
    await page.route(
      replaceRoute,
      async (route) => {
        originalBody = route.request().postData();
        const response = await route.fetch();
        expect(response.ok(), 'original command reached the native owner').toBe(
          true
        );
        await route.abort('connectionreset');
      },
      { times: 1 }
    );
    await panel
      .getByRole('button', { name: 'Add language', exact: true })
      .click();
    const retry = panel.getByRole('button', {
      name: 'Retry save',
      exact: true
    });
    await expect(retry).toBeVisible();
    await expect(
      panel.getByRole('button', { name: 'Add language', exact: true })
    ).toBeDisabled();
    expect(
      (await tenant()).siteLanguageSelection.enabledLanguages.map(
        ({ locale }) => locale
      )
    ).toContain('fr');
    expect(
      originalBody,
      'captured payload of the committed request'
    ).not.toBeNull();
    const retryRequest = page.waitForRequest(
      (request) =>
        new URL(request.url()).pathname.endsWith(
          '/api/fn/tenant/languages/replace'
        ) && request.method() === 'POST'
    );
    await retry.click();
    expect(
      (await retryRequest).postData(),
      'retry keeps the payload, revision and key'
    ).toBe(originalBody);
    await expect(
      localeRow('fr').getByText('Français · fr', { exact: true })
    ).toBeVisible();
    await expect(retry).toHaveCount(0);

    await rowButton('fr', 'Edit names').click();
    await expect(codeField).toBeDisabled();
    await nameField.fill('French QA');
    await nativeNameField.fill('Français QA');
    await panel
      .getByRole('button', { name: 'Save names', exact: true })
      .click();
    await expect(
      localeRow('fr').getByText('Français QA · fr', { exact: true })
    ).toBeVisible();
    await page.reload();
    await expect(
      localeRow('fr').getByText('Français QA · fr', { exact: true })
    ).toBeVisible();
    expect(
      (await tenant()).siteLanguageSelection.enabledLanguages
    ).toContainEqual({
      locale: 'fr',
      name: 'French QA',
      nativeName: 'Français QA'
    });
  });

  await test.step('switch the default to French, then restore English', async () => {
    await rowButton('fr', 'Make default').click();
    await expect(
      localeRow('fr').getByText('Default', { exact: true })
    ).toBeVisible();
    await expect(rowButton('fr', 'Disable')).toHaveCount(0);
    expect((await tenant()).siteLanguageSelection.defaultLocale).toBe('fr');
    await rowButton('en', 'Make default').click();
    await expect(
      localeRow('en').getByText('Default', { exact: true })
    ).toBeVisible();
    expect((await tenant()).siteLanguageSelection.defaultLocale).toBe('en');
  });

  const key = () => randomUUID();
  const tag = key().slice(0, 8);
  const translations: Translation[] = [
    { locale: 'en', title: `Browser mug ${tag}`, handle: `browser-mug-${tag}` },
    { locale: 'ru', title: `Кружка ${tag}`, handle: `browser-ru-${tag}` },
    { locale: 'fr', title: `Tasse témoin ${tag}`, handle: `browser-fr-${tag}` }
  ];
  let productId: string;
  const publicTitle = async (locale: string) => {
    const {
      storefrontProductCatalog: { items }
    } = await graphql<{
      storefrontProductCatalog: { items: { id: string; title: string }[] };
    }>(
      request,
      'query($locale:String!) { storefrontProductCatalog(locale:$locale) { items { id title } } }',
      { locale },
      { locale }
    );
    return items.find(({ id }) => id === productId)?.title;
  };

  await test.step('create, save, reload and publish a three-language Product through its owner API', async () => {
    const { enabledModules } = await graphql<{ enabledModules: string[] }>(
      request,
      '{ enabledModules(limit:100) }',
      {},
      auth
    );
    const order = [
      'tenant',
      'cart',
      'customer',
      'events',
      'taxonomy',
      'product',
      'region',
      'pricing',
      'inventory',
      'order',
      'payment',
      'fulfillment',
      'commerce'
    ];
    for (const slug of order.filter((slug) => !enabledModules.includes(slug))) {
      const result = await graphql<{ toggleModule: { enabled: boolean } }>(
        request,
        'mutation($slug:String!,$key:UUID!) { toggleModule(moduleSlug:$slug,enabled:true,expectedRevision:0,idempotencyKey:$key) { enabled } }',
        { slug, key: key() },
        auth
      );
      expect(
        result.toggleModule.enabled,
        `Enable ${slug} for the isolated fixture`
      ).toBe(true);
    }

    const { createProduct } = await graphql<{
      createProduct: { id: string; revision: number };
    }>(
      request,
      'mutation($input:CreateProductInput!,$key:String!) { createProduct(input:$input,idempotencyKey:$key) { id revision } }',
      {
        key: key(),
        input: {
          translations: [translations[0]],
          variants: [
            {
              sku: `SMOKE-${tag}`,
              prices: [{ currencyCode: 'USD', amount: '10.00' }],
              inventoryQuantity: 3
            }
          ],
          productType: 'simple',
          publish: false
        }
      },
      auth
    );
    productId = createProduct.id;
    expect(await publicTitle('en')).toBeUndefined();

    await graphql(
      request,
      'mutation($id:UUID!,$input:UpdateProductInput!,$key:String!) { updateProduct(id:$id,input:$input,idempotencyKey:$key) { id } }',
      {
        id: productId,
        key: key(),
        input: { revision: createProduct.revision, translations }
      },
      auth
    );
    const { product } = await graphql<{
      product: { translations: Translation[] };
    }>(
      request,
      'query($t:UUID!,$id:UUID!) { product(tenantId:$t,id:$id,locale:"en",includeAllTranslations:true) { translations { locale title handle } } }',
      { t: bootstrap.id, id: productId },
      auth
    );
    expect(product.translations).toHaveLength(3);
    expect(product.translations).toEqual(expect.arrayContaining(translations));
    const { publishProduct } = await graphql<{
      publishProduct: { status: string };
    }>(
      request,
      'mutation($id:UUID!,$key:String!) { publishProduct(id:$id,idempotencyKey:$key) { status } }',
      { id: productId, key: key() },
      auth
    );
    expect(publishProduct.status).toBe('ACTIVE');
    for (const { locale, title } of translations) {
      await expect.poll(() => publicTitle(locale)).toBe(title);
    }
  });

  await test.step('disable French without deleting the translation; restore it', async () => {
    await rowButton('fr', 'Disable').click();
    await expect(rowButton('fr', 'Enable')).toBeVisible();
    expect(
      (await tenant()).siteLanguageSelection.enabledLanguages.map(
        ({ locale }) => locale
      )
    ).not.toContain('fr');
    await expect.poll(() => publicTitle('fr')).toBe(translations[0].title);
    await rowButton('fr', 'Enable').click();
    await expect(rowButton('fr', 'Disable')).toBeVisible();
    await expect.poll(() => publicTitle('fr')).toBe(translations[2].title);
  });
});
