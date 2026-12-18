/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */
import { expect, test } from '@playwright/test';

const locales = {
  en: {
    remove: 'Remove axis from configuration',
    preview: 'Preview changes',
    conflict: 'These SKUs would have the same combination',
    apply: 'Apply reviewed mapping',
    leptosTitle: 'e.g. Oxford Winter Jacket...'
  },
  ru: {
    remove: 'Убрать ось из конфигурации',
    preview: 'Предпросмотр изменений',
    conflict: 'Эти SKU получат одинаковую комбинацию',
    apply: 'Применить проверенные соответствия',
    leptosTitle: 'Например, Зимняя куртка Oxford...'
  }
} as const;

const uuid = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/iu;

for (const host of ['next', 'leptos'] as const) {
  for (const locale of ['en', 'ru'] as const) {
    const target = `RUSTOK_PRODUCT_AXES_${host.toUpperCase()}_${locale.toUpperCase()}`;
    test(`${host} (${locale}) previews removing Size without merging SKUs`, async ({
      browser
    }) => {
      const editor = process.env[`${target}_EDITOR_URL`];
      test.skip(!editor, `Set ${target}_EDITOR_URL for a disposable catalog`);
      const url = new URL(editor!);
      expect(url.username || url.password || url.hash).toBe('');
      expect(['http:', 'https:']).toContain(url.protocol);
      const state =
        process.env[`RUSTOK_PRODUCT_AXES_${host.toUpperCase()}_STORAGE_STATE`];
      const variants =
        process.env.RUSTOK_PRODUCT_AXES_COLLISION_SKU_IDS?.split(',') ?? [];
      const size =
        process.env[`RUSTOK_PRODUCT_AXES_${locale.toUpperCase()}_SIZE_LABEL`];
      const nextPort = process.env.RUSTOK_PRODUCT_AXES_LOCAL_NEXT_PORT;
      const localOrigin =
        host === 'leptos'
          ? process.env.RUSTOK_PRODUCT_AXES_LOCAL_LEPTOS_ORIGIN
          : nextPort && `http://127.0.0.1:${nextPort}`;
      const localLogin = !state && !!localOrigin;
      if (localLogin) {
        expect(url.hostname).toBe('127.0.0.1');
        expect(url.origin).toBe(localOrigin);
      } else {
        expect(state, 'authenticated storage state for this host').toBeTruthy();
      }
      expect(
        size,
        'exact localized Size axis label in the fixture'
      ).toBeTruthy();
      expect(variants).toHaveLength(2);
      expect(new Set(variants).size).toBe(2);
      expect(variants.every((id) => uuid.test(id))).toBe(true);

      const copy = locales[locale];
      const context = await browser.newContext({ storageState: state });
      try {
        const page = await context.newPage();
        if (localLogin) {
          const email =
            process.env[
              `RUSTOK_PRODUCT_AXES_LOCAL_${host.toUpperCase()}_EMAIL`
            ];
          const password =
            process.env[
              `RUSTOK_PRODUCT_AXES_LOCAL_${host.toUpperCase()}_PASSWORD`
            ];
          if (!email || !password)
            throw new Error('Local Product fixture credentials are missing');
          const isLeptos = host === 'leptos';
          const login = isLeptos ? '/admin/login' : '/auth/sign-in?locale=en';
          await page.goto(new URL(login, url).href);
          if (isLeptos && locale === 'ru')
            await page
              .getByRole('combobox', { name: 'Language' })
              .selectOption('ru');
          const prefix = isLeptos ? '#signin-' : '#';
          await page.locator(prefix + 'tenant').fill('catalog-pilot');
          await page.locator(prefix + 'email').fill(email);
          await page.locator(prefix + 'password').fill(password);
          await page.locator('button[type="submit"]').click();
          await expect(page).toHaveURL(/\/dashboard(?:[/?]|$)/u, {
            timeout: 90_000
          });
        }
        const response = await page.goto(url.href);
        expect(response?.ok()).toBe(true);

        const title =
          host === 'next'
            ? page.locator('#product-title')
            : page.getByPlaceholder(copy.leptosTitle, { exact: true });
        await expect(title).not.toHaveValue('');
        const savedTitle = await title.inputValue();
        await title.fill('Unsaved axis preview title');
        const remove = page.getByRole('button', {
          name: `${copy.remove}: ${size}`,
          exact: true
        });
        const preview = page.getByRole('button', {
          name: copy.preview,
          exact: true
        });
        await expect(remove).toBeEnabled();
        await expect(preview).toBeEnabled();
        await remove.focus();
        await page.keyboard.press('Enter');
        await expect(remove).toHaveCount(0);
        await expect(preview).toBeFocused();
        await page.keyboard.press('Enter');

        const collision = page
          .getByRole('listitem')
          .filter({ hasText: copy.conflict });
        await expect(collision).toHaveCount(1);
        for (const variant of variants) {
          await expect(collision).toContainText(variant);
        }
        await expect(
          page.getByRole('button', { name: copy.apply, exact: true })
        ).toBeDisabled();
        await expect(title).toHaveValue('Unsaved axis preview title');

        // Preview is not a write: reopening the actual editor restores the
        // saved Size axis and the original document, not the local proposal.
        await page.reload();
        await expect(remove).toBeEnabled();
        await expect(title).toHaveValue(savedTitle);
      } finally {
        await context.close();
      }
    });
  }
}
