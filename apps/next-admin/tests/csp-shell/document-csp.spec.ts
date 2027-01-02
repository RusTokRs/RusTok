import { expect, test, type Page, type Response } from '@playwright/test';

function policyNonce(response: Response | null, status = 200): string {
  expect(response?.status()).toBe(status);
  const policy = response?.headers()['content-security-policy'] ?? '';
  const nonce = policy.match(/'nonce-([^']+)'/)?.[1];
  expect(nonce).toBeTruthy();
  expect(response?.headers()['cache-control']).toContain('no-store');
  expect(policy).toContain("script-src-attr 'none'");
  expect(policy).toContain("style-src-attr 'none'");
  expect(policy).toContain("frame-ancestors 'none'");
  expect(policy).toContain("frame-src 'self'");
  expect(policy).not.toMatch(/unsafe-inline|unsafe-eval/);
  if (!nonce) throw new Error('Missing strict CSP nonce');
  return nonce;
}

async function observeViolations(page: Page) {
  await page.addInitScript(() => {
    const violations: string[] = [];
    Object.defineProperty(window, '__adminCspViolations', { value: violations });
    document.addEventListener('securitypolicyviolation', (event) => {
      if (event.disposition === 'enforce') violations.push(event.effectiveDirective);
    });
  });
  return async () => page.evaluate(async () => {
    await new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
    return (window as unknown as { __adminCspViolations: string[] }).__adminCspViolations;
  });
}

test('strict admin document nonces rotate, survive client navigation, and reject forged ingress', async ({ page, request }) => {
  const violations = await observeViolations(page);
  const raw = await request.get('/auth/sign-in', {
    headers: {
      accept: 'text/html',
      'x-nonce': 'attacker123',
      'content-security-policy': "script-src 'unsafe-inline'",
      'content-security-policy-report-only': "style-src 'unsafe-inline'"
    }
  });
  expect(raw.status()).toBe(200);
  const rawNonce = raw.headers()['content-security-policy'].match(/'nonce-([^']+)'/)?.[1];
  expect(rawNonce).toBeTruthy();
  const rawHtml = await raw.text();
  expect(rawNonce).not.toBe('attacker123');
  expect(rawHtml).not.toContain('nonce="attacker123"');
  const nonce = policyNonce(await page.goto('/auth/sign-in'));
  expect(nonce).not.toBe(rawNonce);
  const scripts = page.locator('script');
  expect(await scripts.count()).toBeGreaterThan(1);
  expect(await scripts.evaluateAll(tags => tags.map(tag => (tag as HTMLScriptElement).nonce))).toEqual(
    expect.arrayContaining([nonce])
  );
  const inline = page.locator('script:not([src])');
  expect(await inline.count()).toBeGreaterThan(0);
  expect((await inline.evaluateAll(tags => tags.map(tag => (tag as HTMLScriptElement).nonce))).every(value => value === nonce)).toBe(true);
  await expect(page.getByRole('heading', { name: 'Sign in to admin' })).toBeVisible();
  expect(await violations()).toEqual([]);
  const timeOrigin = await page.evaluate(() => performance.timeOrigin);
  await page.locator('a[href="/reset-password"]').click();
  await expect(page).toHaveURL(/\/reset-password$/);
  await expect(page.getByRole('heading', { name: 'Request reset email' })).toBeVisible();
  expect(await page.evaluate(() => performance.timeOrigin)).toBe(timeOrigin);
  expect(await violations()).toEqual([]);
  const rotated = policyNonce(await page.reload());
  expect(rotated).not.toBe(nonce);
  expect(await violations()).toEqual([]);

  // Dotted routes which merely begin with an excluded prefix still get CSP.
  for (const path of ['/api/auth-probe.missing', '/richtext/frame-probe.missing', '/missing.route']) {
    const missing = await request.get(path, { headers: { accept: 'text/html', 'sec-fetch-dest': 'image' } });
    expect(missing.status()).toBe(404);
    expect(missing.headers()['content-security-policy']).toContain("script-src 'self' 'nonce-");
    expect(missing.headers()['cache-control']).toContain('no-store');
  }
});

test('strict admin native language selector keeps locale and navigation under CSP', async ({ page, context }) => {
  const violations = await observeViolations(page);
  const nonce = policyNonce(await page.goto('/auth/sign-in?locale=ru'));
  await expect(page.getByRole('heading', { name: 'Вход в админ-панель' })).toBeVisible();
  const selector = page.getByRole('combobox', { name: 'Язык' });
  await expect(selector).toHaveValue('ru');
  await expect(selector.locator('option')).toHaveCount(2);
  await expect(page.locator('select[style], [data-slot="select-value"][style]')).toHaveCount(0);
  expect(await violations()).toEqual([]);
  await selector.selectOption('en');
  await expect(page.locator('html')).toHaveAttribute('lang', 'en');
  await expect(page.getByRole('heading', { name: 'Sign in to admin' })).toBeVisible();
  await expect(page.getByRole('combobox', { name: 'Language' })).toHaveValue('en');
  await expect(page).toHaveURL(/\/auth\/sign-in$/);
  expect((await context.cookies()).find(cookie => cookie.name === 'rustok-admin-locale')?.value).toBe('en');
  expect(await violations()).toEqual([]);
  const rotated = policyNonce(await page.reload());
  expect(rotated).not.toBe(nonce);
  await expect(page.getByRole('combobox', { name: 'Language' })).toHaveValue('en');
  expect(await violations()).toEqual([]);
});

test('strict admin CSP blocks parser-inline script and style probes but leaves real login usable', async ({ page }) => {
  const violations = await observeViolations(page);
  let policy = '';
  await page.route('**/auth/sign-in', async route => {
    const upstream = await route.fetch();
    const headers = { ...upstream.headers() };
    policy = headers['content-security-policy'];
    const html = await upstream.text();
    expect(html).toContain('</head>');
    const probe = '<script data-admin-csp-probe="true">document.documentElement.setAttribute("data-probe-executed","yes")</script>';
    delete headers['content-length'];
    delete headers['content-encoding'];
    await route.fulfill({ response: upstream, headers, body: html.replace('</head>', probe + '</head>') });
  }, { times: 1 });
  const response = await page.goto('/auth/sign-in');
  policyNonce(response);
  expect(response?.headers()['content-security-policy']).toBe(policy);
  await expect(page.locator('script[data-admin-csp-probe]')).toHaveCount(1);
  await expect(page.locator('html')).not.toHaveAttribute('data-probe-executed', 'yes');
  await expect(page.getByRole('heading', { name: 'Sign in to admin' })).toBeVisible();
  await expect.poll(violations).toEqual(['script-src-elem']);
  await page.evaluate(() => {
    const probe = document.createElement('div');
    probe.id = 'admin-csp-probe';
    probe.textContent = 'probe';
    document.body.append(probe);
    probe.setAttribute('style', 'color: rgb(111, 222, 123)');
    const style = document.createElement('style');
    style.textContent = '#admin-csp-probe { background-color: rgb(222, 111, 123); }';
    document.head.append(style);
  });
  await expect.poll(violations).toEqual(expect.arrayContaining(['script-src-elem', 'style-src-elem', 'style-src-attr']));
  const probe = page.locator('#admin-csp-probe');
  await expect(probe).not.toHaveCSS('color', 'rgb(111, 222, 123)');
  await expect(probe).not.toHaveCSS('background-color', 'rgb(222, 111, 123)');
});

test('isolated richtext keeps its owner policy and auth API retains its response boundary', async ({ request }) => {
  const frame = await request.get('/richtext/frame');
  expect(frame.status()).toBe(200);
  const policy = frame.headers()['content-security-policy'];
  expect(policy).toContain("default-src 'none'");
  expect(policy).toContain("frame-ancestors 'self'");
  expect(policy).toContain("style-src-attr 'unsafe-inline'");
  expect(policy).not.toContain("'nonce-");
  expect(frame.headers()['content-security-policy-report-only']).toBeUndefined();
  const auth = await request.get('/api/auth/session');
  expect(auth.status()).toBe(200);
  expect(auth.headers()['content-type']).toContain('application/json');
  expect(auth.headers()['content-security-policy-report-only']).toBeUndefined();
  expect(auth.headers()['content-security-policy']).toBeUndefined();
});
