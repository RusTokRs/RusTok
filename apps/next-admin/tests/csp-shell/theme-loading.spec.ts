import { createServer, type Server } from 'node:http';
import { expect, test, type Page } from '@playwright/test';

let fixture: Server;
let loginDelay = 0;
let resetStatus = 200;

test.beforeAll(async () => {
  fixture = createServer((request, response) => {
    if (request.method === 'POST' && request.url === '/api/auth/reset/request') {
      request.resume();
      request.once('end', () => {
        response.writeHead(resetStatus, { 'Content-Type': 'application/json' });
        response.end(JSON.stringify(resetStatus === 200 ? { status: 'ok' } : { status: 'rejected' }));
      });
      return;
    }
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

async function installStyleObserver(page: Page) {
  await page.addInitScript(() => {
    const observed: string[] = [];
    const lastText = new WeakMap<HTMLStyleElement, string>();
    const recordStyle = (style: HTMLStyleElement) => {
      const css = style.textContent ?? '';
      if (css && lastText.get(style) !== css) {
        lastText.set(style, css);
        observed.push(css);
      }
    };
    const observeStyles = (records: MutationRecord[]) => {
      for (const mutation of records) {
        for (const node of [...mutation.addedNodes, ...mutation.removedNodes]) {
          if (node instanceof HTMLStyleElement) recordStyle(node);
          else if (node instanceof Element) node.querySelectorAll('style').forEach(recordStyle);
        }
      }
      document.querySelectorAll('style').forEach(recordStyle);
      const root = document.documentElement;
      if (root) {
        root.dataset.observedRuntimeStyles = JSON.stringify(observed);
      }
    };
    new MutationObserver(observeStyles).observe(document, {
      childList: true,
      subtree: true,
      characterData: true
    });
  });
  return async () => {
    const text = await page.locator('html').getAttribute('data-observed-runtime-styles');
    if (text === null) throw new Error('Runtime stylesheet observer did not initialize');
    return JSON.parse(text) as string[];
  };
}

test('system theme switches update browser chrome without injected transition styles', async ({ page }) => {
  // Starting dark forces the host metadata effect to run: SSR meta is light.
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.addInitScript(() => localStorage.setItem('theme', 'system'));
  const observedStyles = await installStyleObserver(page);
  await page.goto('/auth/sign-in');
  await expect(page.getByRole('heading', { name: 'Sign in to admin' })).toBeVisible();
  await assertScheme(page, 'dark');

  const initialStyles = await observedStyles();
  expect(initialStyles.filter(css => /transition\s*:\s*none/i.test(css)), 'Runtime transition styles must be absent').toEqual([]);
  expect(initialStyles.filter(css => /data-sonner/.test(css)), 'Legacy toast stylesheet must be absent').toEqual([]);

  await page.emulateMedia({ colorScheme: 'light' });
  await assertScheme(page, 'light');
  await page.emulateMedia({ colorScheme: 'dark' });
  await assertScheme(page, 'dark');
  await expect(page.locator('html')).not.toHaveClass(/\btheme-switching\b/);
  // Retain every observed style element (even if removed); any extra or
  // modified stylesheet introduced by either switch fails the test.
  expect(await observedStyles(), 'Theme switch introduced runtime styles').toEqual(initialStyles);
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


test('real reset request success and rejection use static, dismissible notices', async ({ page }) => {
  const observedStyles = await installStyleObserver(page);
  await page.goto('/reset-password');
  await expect(page.getByRole('heading', { name: 'Request reset email' })).toBeVisible();
  await page.getByLabel('Email').fill('fixture@example.test');
  const initialStyles = await observedStyles();
  const notifications = page.getByRole('list', { name: 'Notifications' });
  const button = page.getByRole('button', { name: 'Send reset link' });
  try {
    resetStatus = 200;
    await button.click();
    const success = notifications.getByRole('status');
    await expect(success).toHaveText('If an account matches, a reset link will be sent.');
    const close = notifications.getByRole('button', { name: 'Dismiss notification' });
    await close.focus();
    // Keyboard focus must pause the four-second success lifetime.
    await page.waitForTimeout(4300);
    await expect(success).toBeVisible();
    expect(await notifications.locator('[style]').count()).toBe(0);
    expect(await notifications.getAttribute('style')).toBeNull();
    await close.click();
    await expect(success).toHaveCount(0);

    resetStatus = 503;
    await button.click();
    const error = notifications.getByRole('alert');
    await expect(error).toHaveText('Could not request a reset link. Check the workspace and try again.');
    expect(await notifications.locator('[style]').count()).toBe(0);
    expect(await observedStyles(), 'Notifications introduced a runtime stylesheet').toEqual(initialStyles);
    await page.mouse.move(0, 0);
    await expect(error).toHaveCount(0, { timeout: 8000 });
  } finally {
    resetStatus = 200;
  }
});
