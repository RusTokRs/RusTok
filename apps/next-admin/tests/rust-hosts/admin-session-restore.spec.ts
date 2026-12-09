import { expect, test } from '@playwright/test';

test('embedded admin restores the session after visiting the storefront in the same tab', async ({
  page,
  baseURL
}) => {
  test.skip(
    process.env.RUSTOK_BROWSER_MUTATIONS !== '1',
    'Requires an explicitly opted-in, disposable browser database.'
  );
  expect(baseURL && new URL(baseURL).hostname).toBe('127.0.0.1');
  expect(process.env.RUSTOK_BROWSER_TENANT_SLUG ?? 'default').toBe('default');
  const email = process.env.SUPERADMIN_EMAIL;
  const password = process.env.SUPERADMIN_PASSWORD;
  if (!email?.endsWith('@example.invalid') || !password) {
    throw new Error('Dedicated fixture credentials are required');
  }

  await page.goto('/admin/login');
  await page.locator('#signin-tenant').fill('default');
  await page.locator('#signin-email').fill(email);
  await page.locator('#signin-password').fill(password);
  await page.locator('form button[type=submit]').click();
  await expect(page).toHaveURL(/\/admin\/dashboard(?:\?|$)/);

  const storefront = await page.goto('/en');
  expect(storefront?.status()).toBe(200);
  await expect(page).toHaveTitle('RusToK Storefront');

  const [refresh, admin] = await Promise.all([
    page.waitForResponse(
      (response) =>
        new URL(response.url()).pathname === '/api/fn/auth/refresh-token' &&
        response.request().method() === 'POST'
    ),
    page.goto('/admin/modules/tenant')
  ]);
  expect(admin?.status()).toBe(200);
  expect(refresh.status(), 'Restore the real admin session after a full navigation').toBe(200);
  await expect(page.getByRole('heading', { name: 'Site languages', exact: true })).toBeVisible();
});
