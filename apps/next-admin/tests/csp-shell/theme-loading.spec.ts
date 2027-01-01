import { createServer, type Server } from 'node:http';
import { expect, test, type Page } from '@playwright/test';

let fixture: Server;
let loginDelay = 0;

test.beforeAll(async () => {
  fixture = createServer((request, response) => {
    if (request.url !== '/api/auth/login-options') {
      response.writeHead(404).end();
      return;
    }
    setTimeout(() => {
      response.writeHead(200, { 'Content-Type': 'application/json' });
      response.end(JSON.stringify({ mode: 'fixed', slug: 'fixture' }));
    }, loginDelay);
  });
  await new Promise<void>((resolve, reject) => {
    fixture.once('error', reject);
    fixture.listen(3268, '127.0.0.1', resolve);
  });
});

test.afterAll(async () => {
  await new Promise<void>((resolve, reject) => {
    fixture.close(error => error ? reject(error) : resolve());
  });
});

async function assertScheme(page: Page, mode: 'dark' | 'light') {
  const root = page.locator('html');
  if (mode === 'dark') await expect(root).toHaveClass(/\bdark\b/);
  else await expect(root).not.toHaveClass(/\bdark\b/);
  await expect.poll(() => root.evaluate(el => getComputedStyle(el).colorScheme)).toBe(mode);
  await expect(page.locator('meta[name="theme-color"]')).toHaveAttribute(
    'content', mode === 'dark' ? '#09090b' : '#ffffff'
  );
  expect(await root.evaluate(el => el.style.colorScheme)).toBe('');
}

test('persisted user theme is class-only across a full reload', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('theme', 'dark'));
  await page.goto('/auth/sign-in');
  await expect(page.getByRole('heading', { name: 'Sign in to admin' })).toBeVisible();
  await assertScheme(page, 'dark');
  await page.reload();
  await assertScheme(page, 'dark');
  await page.locator('a[href="/reset-password"]').click();
  await expect(page).toHaveURL(/\/reset-password$/);
  await assertScheme(page, 'dark');
});

test('system theme switches update browser chrome without injected transition styles', async ({ page }) => {
  await page.emulateMedia({ colorScheme: 'light' });
  await page.addInitScript(() => {
    localStorage.setItem('theme', 'system');
    document.addEventListener('DOMContentLoaded', () => {
      const injected: string[] = [];
      document.documentElement.dataset.injectedThemeStyles = '0';
      new MutationObserver(records => {
        for (const record of records) {
          for (const added of record.addedNodes) {
            if (added instanceof HTMLStyleElement && /transition\s*:\s*none/i.test(added.textContent ?? '')) {
              injected.push(added.textContent ?? '');
            }
          }
        }
        document.documentElement.dataset.injectedThemeStyles = String(injected.length);
      }).observe(document.head, { childList: true });
    });
  });
  await page.goto('/auth/sign-in');
  await assertScheme(page, 'light');
  await page.emulateMedia({ colorScheme: 'dark' });
  await assertScheme(page, 'dark');
  await page.emulateMedia({ colorScheme: 'light' });
  await assertScheme(page, 'light');
  await expect(page.locator('html')).toHaveAttribute('data-injected-theme-styles', '0');
  await expect(page.locator('html')).not.toHaveClass(/\btheme-switching\b/);
});

test('slow route streams a native indeterminate progress control and removes it when ready', async ({ page }) => {
  loginDelay = 3500;
  try {
    await page.goto('/auth/sign-in', { waitUntil: 'commit' });
    const progress = page.getByRole('progressbar', { name: 'Loading page…' });
    await expect(progress).toBeVisible();
    expect(await progress.getAttribute('value')).toBeNull();
    expect(await progress.getAttribute('style')).toBeNull();
    await expect(page.getByRole('heading', { name: 'Sign in to admin' })).toBeVisible();
    await expect(progress).toHaveCount(0);
  } finally {
    loginDelay = 0;
  }
});
