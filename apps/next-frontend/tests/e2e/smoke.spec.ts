import { expect, test } from '@playwright/test';

test('next storefront host renders without browser runtime errors', async ({ page }) => {
  const pageErrors: string[] = [];
  page.on('pageerror', (error) => pageErrors.push(error.message));

  const response = await page.goto(process.env.RUSTOK_NEXT_FRONTEND_E2E_SMOKE_PATH ?? '/en');
  expect(response?.status()).toBeLessThan(400);
  await expect(page.locator('body')).toBeVisible();
  await expect.poll(() => pageErrors).toEqual([]);
});

test('the French storefront route renders the bundled French catalog', async ({ page }) => {
  const response = await page.goto('/fr');
  expect(response?.status()).toBe(200);
  expect(new URL(page.url()).pathname).toBe('/fr');
  await expect(page.locator('html')).toHaveAttribute('lang', 'fr');
  // The smoke environment may omit the tenant's GraphQL backend. Verify the French
  // catalog in both the storefront home and the localized unavailable-policy state.
  await expect(page.getByRole('heading', {
    name: /^(Une vitrine facile à personnaliser|Impossible de vérifier la disponibilité des modules)$/,
    level: 1,
  })).toBeVisible();
});

test('storefront search discards stale results and distinguishes unavailable from empty', async ({ page }) => {
  test.skip(
    !process.env.RUSTOK_NEXT_FRONTEND_E2E_URL &&
    !process.env.NEXT_PUBLIC_TENANT_SLUG &&
    !process.env.NEXT_PUBLIC_DEFAULT_TENANT_SLUG,
    'A mounted storefront with tenant module policy is required.'
  );
  const searches: string[] = [];
  let releaseSlow!: () => void;
  const slowResult = new Promise<void>((resolve) => { releaseSlow = resolve; });

  await page.route('**/api/graphql', async (route) => {
    const { query, variables } = route.request().postDataJSON();
    if (query.includes('query StorefrontSearch(')) {
      const search: string = variables.input.query;
      searches.push(search);
      if (searches.length > 20) return route.abort();
      if (search === 'slow') await slowResult;
      const empty = search === 'empty';
      const response = { data: { storefrontSearch: {
        total: empty ? 0 : 1, queryLogId: null, presetKey: null, tookMs: 1,
        engine: 'postgres', rankingProfile: 'balanced',
        facets: empty ? [] : [{ name: 'style', buckets: [{ value: 'shown', label: 'Prior facet', count: 1 }] }],
        items: empty ? [] : [{ id: search, entityType: 'product', sourceModule: 'product', title: `Result for ${search}`,
          snippet: null, score: 1, locale: 'en', url: null, payload: '{}' }]
      } } };
      return route.fulfill({ json: search === 'over-budget' ? {
        ...response,
        errors: [{ message: 'Internal search detail', extensions: { code: 'SEARCH_BUDGET_EXCEEDED' } }],
      } : response });
    }
    if (query.includes('query StorefrontSearchSuggestions(')) {
      return route.fulfill({ json: { data: { storefrontSearchSuggestions: [] } } });
    }
    if (query.includes('query StorefrontSearchFilterPresets')) {
      return route.fulfill({ json: { data: { storefrontSearchFilterPresets: [] } } });
    }
    await route.continue();
  });

  try {
    await page.goto('/en/search');
    const siteSearch = page.getByRole('banner').getByRole('search', { name: 'Search the site' });
    await siteSearch.getByRole('searchbox').fill('canvas');
    await siteSearch.getByRole('button', { name: 'Search the site' }).click();
    await page.waitForURL((url) => /\/(?:en\/)?search$/.test(url.pathname)
      && url.searchParams.get('q') === 'canvas' && !url.searchParams.get('source_modules'));
    await expect(page.getByText('Result for canvas', { exact: true })).toBeVisible();
    const initialSearches = searches.length;
    const field = page.getByPlaceholder('Search products and published content');
    const submit = page.getByRole('button', { name: 'Search', exact: true });
    await field.fill('slow');
    await submit.click();
    await expect.poll(() => searches.includes('slow')).toBe(true);
    await field.fill('latest');
    await submit.click();
    await expect(page.getByText('Result for latest', { exact: true })).toBeVisible();

    const slowResponse = page.waitForResponse((response) =>
      response.url().endsWith('/api/graphql') &&
      response.request().postDataJSON().variables?.input?.query === 'slow' &&
      response.request().postDataJSON().query.includes('query StorefrontSearch(')
    );
    releaseSlow();
    await (await slowResponse).finished();
    await page.evaluate(() => new Promise<void>((resolve) => {
      requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
    }));
    await expect(page.getByText('Result for latest', { exact: true })).toBeVisible();
    await expect(page.getByText('Prior facet (1)', { exact: true })).toBeVisible();
    await field.fill('over-budget');
    await submit.click();
    const unavailable = page.getByRole('alert').filter({ hasText: 'Search is temporarily unavailable' });
    await expect(unavailable).toBeVisible();
    await expect(page.getByText('Result for latest', { exact: true })).toHaveCount(0);
    await expect(page.getByText('Result for over-budget', { exact: true })).toHaveCount(0);
    await expect(page.getByText('Prior facet (1)', { exact: true })).toHaveCount(0);
    await expect(page.getByText('1 hits via', { exact: false })).toHaveCount(0);
    await expect(page.getByText('Internal search detail', { exact: false })).toHaveCount(0);
    await expect(page.getByText('No results', { exact: true })).toHaveCount(0);

    await field.fill('empty');
    await submit.click();
    await expect(page.getByText('No results', { exact: true })).toBeVisible();
    await expect(unavailable).toHaveCount(0);
    expect(searches.slice(initialSearches)).toEqual(['slow', 'latest', 'over-budget', 'empty']);
  } finally {
    releaseSlow();
  }
});

test('both storefronts render the live remote Product catalog', async ({ page, browser }) => {
  const api = process.env.RUSTOK_STOREFRONT_PROBE_API;
  const tenant = process.env.RUSTOK_STOREFRONT_PROBE_TENANT;
  const productId = process.env.RUSTOK_STOREFRONT_PROBE_PRODUCT;
  test.skip(!api || !tenant || !productId, 'Run against the mounted standalone Product fixture.');
  const nativeOrigin = new URL(api!);
  expect(nativeOrigin.hostname).toBe('127.0.0.1');

  const nativePage = await browser.newPage({ extraHTTPHeaders: { 'x-tenant-slug': tenant! } });
  try {
    for (const [storefront, path, searchPlaceholder, emptyMessage] of [
      [
        nativePage,
        new URL('/en/modules/products', nativeOrigin).href,
        'Search published products',
        'No published products are available yet.',
      ],
      [page, '/en/products', 'Search products in catalog...', 'No products found'],
    ] as const) {
      const matches = await storefront.goto(`${path}?search=Published`);
      expect(matches?.status()).toBe(200);
      await expect(storefront.getByText('Published fixture', { exact: true }).first()).toBeVisible();
      await expect(storefront.locator(`a[href*='${productId}']`).first()).toBeVisible();

      const searchBox = storefront.getByPlaceholder(searchPlaceholder, { exact: true });
      await expect(searchBox).toHaveValue('Published');
      await searchBox.fill('no-fixture-match-451e');
      await searchBox.press('Enter');
      await expect(storefront).toHaveURL(/[?&]search=no-fixture-match-451e(?:&|$)/);
      await expect(storefront.getByText(emptyMessage, { exact: true })).toBeVisible();
      await expect(storefront.getByText('Published fixture', { exact: true })).toHaveCount(0);
    }
  } finally {
    await nativePage.close();
  }
});

test('catalog mode uses only the exact Product operation and hides partial results', async ({ page }) => {
  test.skip(
    !process.env.RUSTOK_NEXT_FRONTEND_E2E_URL && !process.env.NEXT_PUBLIC_TENANT_SLUG && !process.env.NEXT_PUBLIC_DEFAULT_TENANT_SLUG,
    'A mounted storefront with tenant module policy is required.'
  );
  const calls: { query: string, inStockOnly: boolean, axisValues: unknown[] }[] = [];
  const excluded: string[] = [];
  const axis = '00000000-0000-0000-0000-000000000100';
  const option = '00000000-0000-0000-0000-000000000101';
  await page.route('**/api/graphql', async (route) => {
    const { query, variables } = route.request().postDataJSON();
    if (query.includes('query StorefrontProductCatalog(')) {
      const input = variables.input;
      calls.push(input);
      expect(route.request().headers()['accept-language']).toBe('en');
      const empty = input.query === 'empty';
      const payload = {
        total: empty ? 0 : 1,
        items: empty ? [] : [{ id: 'p1', title: 'Catalog fixture lamp', url: '/store/products/p1' }],
        axisFacets: empty ? [] : [{ name: `axis:${axis}`, buckets: [{ value: option, label: 'Red SKU', count: 1 }] }],
      };
      return route.fulfill({ json: { data: { storefrontProductCatalogSearch: payload },
        ...(input.query === 'over-budget' ? { errors: [{ message: 'private detail' }] } : {}) } });
    }
    if (query.includes('query StorefrontSearch') || query.includes('query StorefrontFilterPresets')) excluded.push(query);
    return route.continue();
  });
  await page.goto(`/en/search?scope=catalog&q=lamp&sku_facets=${axis}`);
  await expect(page.getByRole('link', { name: 'Catalog fixture lamp' })).toBeVisible();
  await page.getByRole('link', { name: 'Red SKU (1)' }).click();
  await expect.poll(() => calls.at(-1)?.axisValues).toEqual([{ attributeId: axis, optionId: option }]);

  await page.getByRole('checkbox', { name: 'In stock' }).check();
  await page.getByRole('searchbox', { name: 'Product query' }).fill('over-budget');
  await page.getByRole('button', { name: 'Search', exact: true }).click();
  await expect(page.getByRole('alert').filter({ hasText: 'Search is temporarily unavailable' })).toBeVisible();
  await expect(page.getByText('Catalog fixture lamp')).toHaveCount(0);
  await expect(page.getByText('Red SKU')).toHaveCount(0);
  await expect(page.getByText('private detail')).toHaveCount(0);
  expect(calls.at(-1)?.inStockOnly).toBe(true);

  await page.getByRole('searchbox', { name: 'Product query' }).fill('empty');
  await page.getByRole('button', { name: 'Search', exact: true }).click();
  await expect(page.getByText('No results', { exact: true })).toBeVisible();
  expect(excluded).toEqual([]);
});
