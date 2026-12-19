/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */
import { createHash } from 'node:crypto';
import { access, writeFile } from 'node:fs/promises';
import { isAbsolute, join } from 'node:path';
import { expect, test } from '@playwright/test';

const locales = {
  en: {
    remove: 'Remove axis from configuration',
    preview: 'Preview changes',
    conflict: 'These SKUs would have the same combination',
    apply: 'Apply reviewed mapping',
    confirmed: 'I reviewed the full mapping and confirm this configuration.',
    saved: 'Axes applied.',
    pending: 'The outcome is unknown. Retry the exact saved request;',
    retry: 'Retry saved application',
    stale: 'The proposal changed. Preview it again before applying.',
    leptosFresh: 'Open fresh editor (discard unsaved fields)',
    leptosTitle: 'e.g. Oxford Winter Jacket...',
    addTuple: 'Add this draft tuple',
    tuples: ['Color: Red · Size: Small', 'Color: Blue · Size: Large'],
    extraSize: 'Extra Large',
    saveDraft: 'Save document as Draft'
  },
  ru: {
    remove: 'Убрать ось из конфигурации',
    preview: 'Предпросмотр изменений',
    conflict: 'Эти SKU получат одинаковую комбинацию',
    apply: 'Применить проверенные соответствия',
    confirmed: 'Я проверил все соответствия и подтверждаю эту конфигурацию.',
    saved: 'Оси применены.',
    pending: 'Исход неизвестен. Повторите тот же сохранённый запрос,',
    retry: 'Повторить сохранённую операцию',
    stale: 'Предложение изменено. Повторите предпросмотр перед применением.',
    leptosFresh: 'Открыть свежий редактор (отбросить несохранённые поля)',
    leptosTitle: 'Например, Зимняя куртка Oxford...',
    addTuple: 'Добавить этот кортеж',
    tuples: [
      'Цвет: Красный · Размер: Маленький',
      'Цвет: Синий · Размер: Большой'
    ],
    extraSize: 'Очень большой',
    saveDraft: 'Сохранить документ как черновик'
  }
} as const;

const createCategory = process.env.RUSTOK_PRODUCT_AXES_CREATE_CATEGORY;
const limitedRole = process.env.RUSTOK_PRODUCT_AXES_LIMITED_BROWSER === '1';
const reloadSharedOption =
  process.env.RUSTOK_PRODUCT_AXES_SHARED_OPTION_RELOAD === '1';
const lostReplySync = process.env.RUSTOK_PRODUCT_AXES_LOST_REPLY_SYNC;
const staleSync = process.env.RUSTOK_PRODUCT_AXES_STALE_SYNC;
const applyChanges = process.env.RUSTOK_PRODUCT_AXES_APPLY_BROWSER === '1';
const uuid = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/iu;

function expectDictionaryDenied(
  page: import('@playwright/test').Page,
  submit: () => Promise<void>
) {
  return Promise.all([
    page.waitForResponse(
      (response) => {
        const request = response.request();
        return (
          request.method() === 'POST' &&
          /\/graphql$/u.test(new URL(response.url()).pathname) &&
          /\bcreateProductAttributeOption\s*\(/u.test(
            request.postDataJSON()?.query ?? ''
          )
        );
      },
      { timeout: 15_000 }
    ),
    submit()
  ]).then(async ([response]) => {
    const result = await response.json();
    expect(result.data?.createProductAttributeOption ?? null).toBeNull();
    expect(
      result.errors?.some((error: { message?: string }) =>
        error.message?.includes('products:manage required')
      )
    ).toBe(true);
  });
}

async function waitForOwnerWrite(sync: string, caseId: string) {
  expect(isAbsolute(sync)).toBe(true);
  await writeFile(join(sync, `${caseId}.request`), '', { flag: 'wx' });
  await expect
    .poll(
      () =>
        access(join(sync, `${caseId}.committed`)).then(
          () => true,
          () => false
        ),
      { timeout: 15_000 }
    )
    .toBe(true);
}

for (const host of ['next', 'leptos'] as const) {
  for (const locale of ['en', 'ru'] as const) {
    const caseId = `${host.toUpperCase()}_${locale.toUpperCase()}`;
    const target = `RUSTOK_PRODUCT_AXES_${caseId}`;
    const operation = createCategory
      ? 'creates two selected SKU tuples without expanding axes'
      : `${lostReplySync ? 'recovers lost reply for' : staleSync ? 'rejects stale preview for' : applyChanges ? 'applies' : 'previews'} removing Size without merging SKUs`;
    test(`${host} (${locale}) ${operation}`, async ({ browser }) => {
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
      if (applyChanges || createCategory) {
        expect(
          localLogin,
          'writes are allowed only on a disposable loopback fixture'
        ).toBe(true);
      }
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
      const localHttpErrors: string[] = [];
      const diagnosticPaths = new Set([
        '/api/graphql',
        '/api/auth/session/login',
        '/api/auth/session/refresh'
      ]);
      try {
        if (host === 'leptos' && localLogin) {
          // The embedded fixture selects its tenant by header even on HTML navigations.
          // Keep this override on the verified loopback origin; a real deployment is unmodified.
          await context.route(
            (requestUrl) => requestUrl.origin === url.origin,
            (route) => {
              const headers = route.request().headers();
              return route.continue({
                headers: {
                  ...headers,
                  'x-tenant-slug': headers['x-tenant-slug'] ?? 'catalog-pilot'
                }
              });
            }
          );
        }
        let firstFingerprint: string | undefined;
        let replayed = false;
        let allowReplay = false;
        let dropped = false;
        let interceptionFailure = '';
        if (lostReplySync) {
          const graphql =
            host === 'next' ? '/api/rustok/graphql' : '/api/graphql';
          const productId = url.pathname.split('/').at(-1);
          await context.route(new URL(graphql, url).href, async (route) => {
            if (route.request().method() !== 'POST') return route.fallback();
            const payload = route.request().postDataJSON();
            if (
              payload?.operationName !== 'ProductAdminSetVariantAxes' &&
              !/\bmutation\s+ProductAdminSetVariantAxes\b/u.test(
                payload?.query ?? ''
              )
            )
              return route.fallback();
            try {
              const variables = payload.variables;
              const requestLocale = route.request().headers()[
                'accept-language'
              ];
              if (
                variables?.productId !== productId ||
                requestLocale !== locale ||
                typeof variables.idempotencyKey !== 'string' ||
                !variables.idempotencyKey ||
                typeof variables.input?.expectedState !== 'string' ||
                !variables.input.expectedState
              )
                throw new Error(
                  'unexpected mutation scope or missing predecessor'
                );
              const fingerprint = createHash('sha256')
                .update(JSON.stringify({ requestLocale, variables }))
                .digest('hex');
              if (!firstFingerprint) {
                firstFingerprint = fingerprint;
                const reply = await route.fetch({
                  maxRedirects: 0,
                  maxRetries: 0
                });
                const owner = await reply.json();
                if (
                  !reply.ok() ||
                  owner.errors?.length ||
                  !Array.isArray(owner.data?.setProductVariantAxes)
                )
                  throw new Error(
                    'the first owner response did not confirm the write'
                  );
                await waitForOwnerWrite(lostReplySync, caseId);
                await route.abort('failed');
                dropped = true;
              } else {
                if (
                  !allowReplay ||
                  replayed ||
                  fingerprint !== firstFingerprint
                )
                  throw new Error(
                    'replay changed the original request or was not explicitly requested'
                  );
                replayed = true;
                await route.continue();
              }
            } catch (error) {
              // Do not log network errors, headers, mutation values, or response bodies.
              interceptionFailure =
                error instanceof Error &&
                [
                  'unexpected mutation scope or missing predecessor',
                  'the first owner response did not confirm the write',
                  'replay changed the original request or was not explicitly requested'
                ].includes(error.message)
                  ? error.message
                  : 'could not verify the intercepted write';
              await route.abort('failed').catch(() => undefined);
            }
          });
        }
        const page = await context.newPage();
        if (host === 'leptos' && localLogin) {
          page.on('response', (response) => {
            const responseUrl = new URL(response.url());
            if (
              responseUrl.origin === url.origin &&
              diagnosticPaths.has(responseUrl.pathname) &&
              response.status() >= 400 &&
              localHttpErrors.length < 20
            ) {
              localHttpErrors.push(
                `${response.request().method()} ${responseUrl.pathname}: ${response.status()}`
              );
            }
          });
        }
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
          const signInResponse = await page.goto(new URL(login, url).href, {
            waitUntil: isLeptos ? 'domcontentloaded' : 'load',
            timeout: 30_000
          });
          expect(
            signInResponse?.ok(),
            `Sign-in opened with HTTP ${signInResponse?.status()}`
          ).toBe(true);
          if (isLeptos && locale === 'ru')
            await page
              .getByRole('combobox', { name: 'Language' })
              .selectOption('ru');
          const prefix = isLeptos ? '#signin-' : '#';
          const tenantInput = page.locator(prefix + 'tenant');
          await page.locator(prefix + 'email').fill(email);
          await page.locator(prefix + 'password').fill(password);
          // Next renders the default tenant before React takes over the form.
          if (!isLeptos) {
            await tenantInput.fill('');
            await tenantInput.pressSequentially('catalog-pilot');
          } else {
            await tenantInput.fill('catalog-pilot');
          }
          await tenantInput.press('Tab');
          await expect(tenantInput).toHaveValue('catalog-pilot');
          const submit = page.locator('button[type="submit"]');
          if (isLeptos) {
            // Distinguish an HTTP rejection from failure to issue the login request.
            // Never log the request body, cookies, or successful session response.
            const [sessionResponse] = await Promise.all([
              page.waitForResponse(
                (response) =>
                  response.request().method() === 'POST' &&
                  response.url() ===
                    new URL('/api/auth/session/login', url).href,
                { timeout: 20_000 }
              ),
              submit.click()
            ]);
            expect(
              sessionResponse.ok(),
              `Session login returned HTTP ${sessionResponse.status()}`
            ).toBe(true);
          } else {
            await submit.click();
          }
          await expect(page).toHaveURL(/\/dashboard(?:[/?]|$)/u, {
            timeout: isLeptos ? 30_000 : 90_000
          });
        }
        if (createCategory && host === 'leptos' && localLogin) {
          // Follow the normal sidebar link in the signed-in app instead of
          // forcing an unrelated cold cookie refresh before testing creation.
          const sidebar = page.getByRole('complementary');
          await sidebar
            .getByRole('button', {
              name: /^(Products|Товары|Продукты|Каталог товаров)$/u
            })
            .click({ timeout: 12_000 });
          await sidebar
            .locator(`a[href="${url.pathname}"]`)
            .click({ timeout: 12_000 });
          await expect(page).toHaveURL(
            (current) => current.pathname === url.pathname
          );
        } else {
          const response = await page.goto(url.href);
          expect(response?.ok()).toBe(true);
        }

        const title =
          host === 'next'
            ? page.locator('#product-title')
            : page.getByPlaceholder(copy.leptosTitle, { exact: true });
        if (createCategory) {
          const draftTitle = process.env[`${target}_CREATE_TITLE`]!;
          const sizeId = process.env.RUSTOK_PRODUCT_AXES_CREATE_SIZE!;
          expect(uuid.test(createCategory) && uuid.test(sizeId)).toBe(true);
          expect(draftTitle).toBe(`Sparse browser draft ${caseId}`);
          const optionLabel =
            host === 'next' ? 'Тестовый размер' : 'Размер из Leptos';
          const optionCode =
            host === 'next' ? 'editor-shared-size' : 'leptos-shared-size';
          const sizeAxis = page.getByRole('group', {
            name: host === 'next' ? `${size} (allowed)` : sizeId,
            exact: true
          });
          const option = sizeAxis.getByRole('checkbox', {
            name: optionLabel,
            exact: true
          });
          let optionRequests = 0;
          let droppedAfterConfirmation = false;
          if (reloadSharedOption && locale === 'ru') {
            expect(localLogin).toBe(true);
            const graphql =
              host === 'next' ? '/api/rustok/graphql' : '/api/graphql';
            await page.route(new URL(graphql, url).href, async (route) => {
              const request = route.request();
              if (request.method() !== 'POST') return route.fallback();
              const payload = request.postDataJSON();
              if (
                !/\bcreateProductAttributeOption\s*\(/u.test(
                  payload?.query ?? ''
                )
              ) {
                return route.fallback();
              }
              optionRequests += 1;
              if (
                optionRequests !== 1 ||
                payload.variables?.input?.attributeId !== sizeId ||
                payload.variables?.input?.code !== optionCode ||
                payload.variables?.locale !== locale ||
                !uuid.test(payload.variables?.idempotencyKey ?? '')
              ) {
                await route.abort();
                return;
              }
              try {
                const reply = await route.fetch({
                  maxRedirects: 0,
                  maxRetries: 0
                });
                const owner = await reply.json();
                droppedAfterConfirmation =
                  reply.ok() &&
                  !owner.errors?.length &&
                  owner.data?.createProductAttributeOption === true;
              } finally {
                await route.abort();
              }
            });
          }
          const prepareDraft = async (afterReload = false) => {
            await title.fill(draftTitle, { timeout: 15_000 });
            if (host === 'next') {
              await page.locator('#product-type').click();
              await page
                .getByRole('option', { name: 'Variable (Matrix)', exact: true })
                .click();
              await page.locator('#category-select').click();
              await page.getByRole('option', { name: /^Lamps$/iu }).click();
              await page
                .getByRole('group', { name: `${size} (allowed)` })
                .getByRole('checkbox', { name: 'Use as an axis' })
                .check();
            } else {
              await page
                .getByRole('button', { name: /Variable|Вариативный/u })
                .click({ timeout: 12_000 });
              await page
                .locator('select')
                .filter({
                  has: page.locator(`option[value="${createCategory}"]`)
                })
                .selectOption(createCategory, { timeout: 12_000 });
              await page
                .locator('label')
                .filter({
                  has: page.getByText('Add an axis', { exact: true })
                })
                .locator('select')
                .selectOption(sizeId, { timeout: 12_000 });
              await page
                .getByRole('button', { name: 'Add selected axis', exact: true })
                .click({ timeout: 12_000 });
            }

            if (afterReload) await expect(option).toHaveCount(1);
            if (reloadSharedOption) {
              // Start a new local selection; never silently include the test's newly shared values.
              const authored = sizeAxis.getByRole('checkbox', {
                name: /^(Тестовый размер|Размер из Leptos|editor-shared-size|leptos-shared-size)$/u
              });
              for (const checkbox of await authored.all())
                await checkbox.uncheck();
            }
            const extraSize = page.getByRole('checkbox', {
              name: copy.extraSize,
              exact: true
            });
            const excludedTuples = page
              .getByRole('listitem')
              .filter({ hasText: copy.extraSize });
            await expect(extraSize).toBeChecked();
            await expect(excludedTuples.first()).toBeVisible();
            await extraSize.uncheck();
            await expect(extraSize).not.toBeChecked();
            await expect(excludedTuples).toHaveCount(0);

            for (const tuple of copy.tuples) {
              const row = page
                .getByRole('listitem')
                .filter({ has: page.getByText(tuple, { exact: true }) });
              const add = row.getByRole('button', {
                name: new RegExp(`^${copy.addTuple}`, 'u')
              });
              await expect(add).toBeEnabled();
              await add.click();
              await expect(add).toHaveCount(0);
            }

            if (host === 'next') {
              // The editor starts with one blank SKU so a simple Product can be created.
              // Once two explicit tuples are chosen, discard the untouched starter row.
              await page
                .getByRole('group', { name: 'Selected SKU 1', exact: true })
                .getByRole('button', { name: 'Remove draft SKU', exact: true })
                .click();
              await expect(
                page.getByRole('group', { name: /^Selected SKU [12]$/u })
              ).toHaveCount(2);
            } else {
              await expect(
                page.getByRole('button', {
                  name: 'Remove draft SKU',
                  exact: true
                })
              ).toHaveCount(2);
            }
          };
          await prepareDraft();

          if (
            (reloadSharedOption ||
              limitedRole ||
              process.env.RUSTOK_PRODUCT_AXES_AUTHOR_OPTION === '1') &&
            host === 'next' &&
            locale === 'ru'
          ) {
            await page
              .getByRole('group', { name: `${size} (allowed)` })
              .getByRole('button', { name: 'Add shared value' })
              .click();
            const dialog = page.getByRole('dialog');
            await expect(
              dialog.getByText(/changes the shared dictionary/u)
            ).toBeVisible();
            await dialog
              .getByLabel('Option Label', { exact: false })
              .fill(optionLabel);
            await dialog
              .getByLabel('Option Code', { exact: false })
              .fill(optionCode);
            const submit = () =>
              dialog
                .getByRole('button', { name: 'Add Option', exact: true })
                .click();
            const created = page.getByRole('checkbox', {
              name: 'Тестовый размер',
              exact: true
            });
            if (limitedRole) {
              await expectDictionaryDenied(page, submit);
              const cancel = dialog.getByRole('button', {
                name: 'Cancel',
                exact: true
              });
              await expect(cancel).toBeEnabled();
              await cancel.click();
              await expect(created).toHaveCount(0);
            } else if (reloadSharedOption) {
              await submit();
              await expect(
                dialog.getByRole('button', { name: 'Retry same request' })
              ).toBeEnabled();
            } else {
              await submit();
              await expect(dialog).toHaveCount(0);
              await expect(created).toBeVisible();
              await expect(created).not.toBeChecked();
            }
            if (!reloadSharedOption) await expect(dialog).toHaveCount(0);
            // A modal leaves the draft mounted but hides it from the accessibility tree.
            await expect(
              page.getByRole('group', {
                name: /^Selected SKU [12]$/u,
                includeHidden: reloadSharedOption
              })
            ).toHaveCount(2);
          }

          if (
            (reloadSharedOption ||
              limitedRole ||
              process.env.RUSTOK_PRODUCT_AXES_LEPTOS_AUTHOR_OPTION === '1') &&
            host === 'leptos' &&
            locale === 'ru'
          ) {
            const axis = page.getByRole('group', { name: sizeId, exact: true });
            await axis
              .getByRole('button', {
                name: 'Добавить значение в справочник',
                exact: true
              })
              .click();
            await expect(
              axis.getByText(/Будет изменён общий справочник/u)
            ).toBeVisible();
            await axis
              .getByLabel('Название значения', { exact: true })
              .fill(optionLabel);
            await axis
              .getByLabel('Код значения', { exact: true })
              .fill(optionCode);
            const submit = () =>
              axis
                .getByRole('button', {
                  name: 'Сохранить в справочник',
                  exact: true
                })
                .click();
            const created = axis.getByRole('checkbox', {
              name: 'Размер из Leptos',
              exact: true
            });
            if (limitedRole) {
              await expectDictionaryDenied(page, submit);
              await expect(axis.getByRole('alert')).toContainText(
                'Нужны права на справочник'
              );
              await expect(created).toHaveCount(0);
            } else if (reloadSharedOption) {
              await submit();
              await expect(
                axis.getByRole('button', { name: 'Повторить тот же запрос' })
              ).toBeEnabled();
            } else {
              await submit();
              await expect(created).toBeVisible();
              await expect(created).not.toBeChecked();
            }
            await expect(
              page.getByRole('button', {
                name: 'Remove draft SKU',
                exact: true
              })
            ).toHaveCount(2);
          }

          await expect(title).toHaveValue(draftTitle);
          if (reloadSharedOption && locale === 'ru') {
            expect(droppedAfterConfirmation).toBe(true);
            expect(optionRequests).toBe(1);
            const refreshed = await page.reload();
            expect(refreshed?.ok()).toBe(true);
            // This reads the committed dictionary in a new document. The unsaved
            // Product document is entered again, not presented as automatically recovered.
            await expect(title).not.toHaveValue(draftTitle);
            await prepareDraft(true);
            await expect(option).not.toBeChecked();
            expect(optionRequests).toBe(1);
          }
          await page
            .getByRole('button', {
              name: host === 'next' ? 'Create Product' : copy.saveDraft,
              exact: true
            })
            .click();
          await expect(page).toHaveURL(
            host === 'next'
              ? /\/dashboard\/product\/[0-9a-f-]{36}(?:[/?]|$)/u
              : /\/admin\/modules\/product\/edit\/[0-9a-f-]{36}(?:[/?]|$)/u,
            { timeout: 35_000 }
          );
          return;
        }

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
        if (applyChanges) {
          const confirm = page.getByRole('checkbox', {
            name: copy.confirmed,
            exact: true
          });
          const apply = page.getByRole('button', {
            name: copy.apply,
            exact: true
          });
          await expect(confirm).toBeEnabled();
          await expect(collision).toHaveCount(0);
          await expect(apply).toBeDisabled();
          await confirm.check();
          await expect(apply).toBeEnabled();
          if (staleSync) {
            await waitForOwnerWrite(staleSync, caseId);
          }
          await apply.click();
          if (lostReplySync) {
            await expect
              .poll(() => interceptionFailure || dropped, { timeout: 25_000 })
              .toBe(true);
            await expect(
              page.getByText(copy.pending, { exact: false }).first()
            ).toBeVisible();
            await expect(title).toHaveValue('Unsaved axis preview title');
            await page.reload();
            const retry = page.getByRole('button', {
              name: copy.retry,
              exact: true
            });
            await expect(retry).toBeEnabled();
            allowReplay = true;
            await retry.click();
            await expect.poll(() => interceptionFailure || replayed).toBe(true);
            await expect(
              page.getByText(copy.saved, { exact: false }).first()
            ).toBeVisible();
            await expect(title).toHaveValue(savedTitle);
            await expect(remove).toHaveCount(0);
            return;
          }
          if (staleSync) {
            await expect(
              page.getByText(copy.stale, { exact: true }).first()
            ).toBeVisible();
            await expect(apply).toBeDisabled();
            await expect(title).toHaveValue('Unsaved axis preview title');
            await page.reload();
            await expect(title).toHaveValue(savedTitle);
            await expect(remove).toBeVisible();
            // Reload keeps the terminal rejection; the merchant starts a fresh
            // editor explicitly rather than silently reusing the rejected intent.
            await expect(remove).toBeDisabled();
            await expect(
              page.getByRole('button', {
                name: host === 'next' ? 'Open fresh editor' : copy.leptosFresh,
                exact: true
              })
            ).toBeEnabled();
            return;
          }
          await expect(
            page.getByRole('status').filter({ hasText: copy.saved }).first()
          ).toBeVisible();
          await expect(title).toHaveValue('Unsaved axis preview title');
          await page.reload();
          await expect(title).toHaveValue(savedTitle);
          await expect(preview).toBeVisible();
          await expect(remove).toHaveCount(0);
          return;
        }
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
      } catch (error) {
        if (localHttpErrors.length > 0) {
          await test.info().attach('Local API HTTP failures', {
            body: localHttpErrors.join('\n'),
            contentType: 'text/plain'
          });
        }
        throw error;
      } finally {
        await context.close();
      }
    });
  }
}
