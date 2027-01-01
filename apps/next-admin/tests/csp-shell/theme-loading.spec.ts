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
  // Starting dark forces the host metadata effect to run: SSR meta is light.
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.addInitScript(() => {
    localStorage.setItem('theme', 'system');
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
  const observedStyles = async () => {
    const text = await page.locator('html').getAttribute('data-observed-runtime-styles');
    if (text === null) throw new Error('Runtime stylesheet observer did not initialize');
    return JSON.parse(text) as string[];
  };
  await page.goto('/auth/sign-in');
  await expect(page.getByRole('heading', { name: 'Sign in to admin' })).toBeVisible();
  await assertScheme(page, 'dark');

  const initialStyles = await observedStyles();
  // Sonner 2.0.8 ships a pre-existing runtime stylesheet with toast-local
  // transition:none rules, not next-themes' global transition suppressor.
  // This is evidence of a separate strict-CSP blocker, not an allowlist.
  const transitionStyles = initialStyles.filter(css => /transition\s*:\s*none/i.test(css));
  for (const css of transitionStyles) {
    expect(css, 'Unclassified runtime transition stylesheet').toContain('[data-sonner-toast]');
    expect(css, 'Unclassified runtime transition stylesheet').toContain('[data-sonner-toaster]');
    expect(css, 'Global theme-transition suppression must never be injected').not.toMatch(/\*,\s*\*::before,\s*\*::after\s*\{/);
  }
  if (transitionStyles.length) {
    console.log('Existing Sonner runtime stylesheet observed before theme switching; strict admin CSP remains open.');
  }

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
