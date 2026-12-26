import { expect, test } from '@playwright/test';

// A real Leptos Admin test, executed only against the explicit disposable Core
// host prepared by the Rust-host browser workflow. Never retain credentials
// in a screenshot, video or trace.
test.use({ trace: 'off', screenshot: 'off', video: 'off' });

test('embedded Admin rejects invalid login and admits fixture operator', async ({
  request,
  page,
  baseURL
}) => {
  test.skip(
    process.env.RUSTOK_XTASK_BROWSER_DISPOSABLE !== '1',
    'Requires the explicitly reviewed Core Admin browser fixture.'
  );
  expect(baseURL).toBe('http://127.0.0.1:5150');
  expect(process.env.RUSTOK_BROWSER_TENANT_SLUG).toBe('default');
  const email = process.env.RUSTOK_XTASK_BROWSER_EMAIL;
  const password = process.env.RUSTOK_XTASK_BROWSER_PASSWORD;
  if (email !== 'browser-smoke@example.invalid' || !password) {
    throw new Error(
      'Dedicated disposable browser fixture credentials are required'
    );
  }

  const health = await request.get('/health');
  expect(health.status()).toBe(200);
  expect(await health.json()).toMatchObject({ status: 'ok', app: 'rustok' });

  const login = async () => {
    await page.goto('/admin/login');
    await expect(
      page.getByRole('heading', { name: 'Sign in to admin' })
    ).toBeVisible();
    await page.locator('#signin-tenant').fill('default');
    await page.locator('#signin-email').fill(email);
  };

  await login();
  await page
    .locator('#signin-password')
    .fill('invalid-browser-fixture-password');
  await page.locator('form button[type=submit]').click();
  await expect(page.getByRole('alert')).toHaveText(
    'Sign-in failed. Check your credentials or verify your email.'
  );
  await expect(page).toHaveURL(/\/admin\/login(?:[/?#]|$)/);

  // The rejected sign-in must not admit a protected document.
  await page.goto('/admin/profile');
  await expect(page).toHaveURL(/\/admin\/login(?:[/?#]|$)/);

  await login();
  await page.locator('#signin-password').fill(password);
  await page.locator('form button[type=submit]').click();
  await expect(page).toHaveURL(/\/admin\/dashboard(?:[/?#]|$)/);
  await page.goto('/admin/profile');
  await expect(
    page.getByRole('heading', { name: 'Profile & preferences' })
  ).toBeVisible();
  await expect(
    page.getByText(email, { exact: true }).filter({ visible: true }).first()
  ).toBeVisible();
  await page.reload();
  await expect(
    page.getByText(email, { exact: true }).filter({ visible: true }).first()
  ).toBeVisible();
});
