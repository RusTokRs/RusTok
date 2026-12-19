/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium, expect } from '@playwright/test';

// This script is launched by the disposable PostgreSQL host test.
const [api, host, fixtureJson] = process.argv.slice(2);
const { product, selected, color, variants } = JSON.parse(fixtureJson);
const upstream = new URL(api);
assert.equal(upstream.hostname, '127.0.0.1');
assert.equal(upstream.protocol, 'http:');
assert.equal(host, 'catalog-pilot.localhost');
assert.equal(variants.length, 256);
assert.equal(new Set(variants.map(({ id }) => id)).size, 256);

const coordinates = (sku) => {
  const grid = (Number(sku.split('-').at(-1)) * 7) % 600;
  return [Math.floor(grid / 30), Math.floor(grid / 3) % 10, grid % 3];
};
const initial = variants.find(({ id }) => id === selected);
assert.equal(initial?.sku, 'capacity-256-255');
const [initialColor, size, material] = coordinates(initial.sku);
const alternative = variants.find(({ sku }) => {
  const [choice, s, m] = coordinates(sku);
  return choice !== initialColor && s === size && m === material;
});
assert.ok(alternative, 'fixture has no compatible alternative Color');
const colorLabel = `capacity-color-${coordinates(alternative.sku)[0]}`;

const socket = createServer().listen(0, '127.0.0.1');
await once(socket, 'listening');
const { port } = socket.address();
await new Promise((resolve, reject) => socket.close((error) => error ? reject(error) : resolve()));
const next = spawn(process.execPath, [
  'node_modules/next/dist/bin/next', 'dev', '--hostname', '127.0.0.1', '--port', String(port),
], {
  env: {
    PATH: process.env.PATH, HOME: process.env.HOME,
    NEXT_TELEMETRY_DISABLED: '1', RUSTOK_API_URL: api,
    NEXT_PUBLIC_TENANT_SLUG: 'catalog-pilot', RUSTOK_STOREFRONT_WEB_HOSTS: host,
  },
  stdio: ['ignore', process.stderr, process.stderr],
});

const expectedIds = variants.map(({ id }) => id).sort();
let browser;
try {
  let ready = false;
  for (let attempt = 0; attempt < 120 && !ready; attempt++) {
    assert.equal(next.exitCode, null, 'Next stopped before startup');
    try {
      ready = (await fetch(`http://127.0.0.1:${port}`, {
        signal: AbortSignal.timeout(2500),
      })).status === 421;
    } catch {
      // Wait for the Next listener, without warming the Product route.
    }
    if (!ready) await delay(500);
  }
  assert.ok(ready, 'Next did not start');
  browser = await chromium.launch({
    executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE || undefined,
    args: [`--host-resolver-rules=MAP ${host} 127.0.0.1`, '--no-proxy-server'],
  });
  const params = new URLSearchParams({ product_id: product, variant_id: selected, currency: 'USD', quantity: '1' });
  const failures = [];
  for (const site of ['Next', 'Leptos']) {
    const native = site === 'Leptos';
    const origin = native ? `http://${host}:${upstream.port}` : `http://${host}:${port}`;
    const path = native ? '/en/modules/products' : '/en/products/capacity-256';
    const page = await browser.newPage({ locale: 'en-US' });
    const quoteDiagnostics = [];
    if (native) {
      const isQuote = (url) => new URL(url).pathname.includes('storefront-buyer-quote');
      page.on('requestfailed', (request) => {
        if (isQuote(request.url())) quoteDiagnostics.push({ failure: request.failure()?.errorText });
      });
      page.on('response', async (response) => {
        const request = response.request();
        if (!isQuote(request.url())) return;
        const entry = { method: request.method(), status: response.status() };
        quoteDiagnostics.push(entry);
        try {
          const payload = request.postDataJSON()?.request;
          entry.quantity = payload?.pricing?.quantity;
          entry.variantCount = payload?.variant_ids?.length;
          const body = await response.json();
          entry.returnedVariants = body.variants?.length;
          entry.code = body.code ?? body.extensions?.code;
          if (!response.ok()) entry.message = String(body.message ?? '').slice(0, 250);
        } catch { /* No JSON body on a non-JSON transport failure. */ }
      });
    }

    const price = (amount) => page.getByText(new RegExp(`^(?:USD\\s*|\\$)?${amount}(?:\\.0+)?(?:\\s*USD)?$`));
    try {
      const start = performance.now();
      const navigation = await page.goto(`${origin}${path}?${params}`, { timeout: 90_000 });
      assert.ok(navigation, `${site} Product route did not respond`);
      const duration = Math.round(performance.now() - start);
      assert.ok(navigation.ok(), `${site} Product route HTTP ${navigation.status()} after ${duration}ms: ${(await page.locator('body').innerText()).slice(0, 300)}`);
      console.log(`capacity Product page ${site}: HTTP ${navigation.status()} in ${duration}ms`);
      await expect(page.getByText(initial.sku, { exact: true })).toBeVisible({ timeout: 30_000 });
      await expect(price(37)).toBeVisible({ timeout: 30_000 });
      if (native) {
        const document = await browser.newPage({ locale: 'en-US', javaScriptEnabled: false });
        try {
          const response = await document.goto(`${origin}${path}?${params}`, { timeout: 35_000 });
          assert.equal(response?.status(), 200, 'Leptos document without JavaScript');
          const buyer = document.locator('[data-product-buyer="true"]');
          await expect(buyer.getByText(initial.sku, { exact: true })).toBeVisible();
          await expect(buyer.getByText(/^(?:USD\s*|\$)?37(?:\.0+)?(?:\s*USD)?$/)).toBeVisible();
        } finally {
          await document.close();
        }
      }
      if (native) {
        const option = page.locator(`[id="product-axis-${color}"]`).getByRole('button', { name: colorLabel, exact: true });
        await expect(option).toBeEnabled({ timeout: 30_000 });
        await option.click();
      } else {
        // The server-rendered controls can already be visible before React
        // binds onChange. This link appears only after the buyer's first effect.
        await expect(page.getByRole('link', { name: 'Link to this selection', exact: true })).toBeVisible({ timeout: 30_000 });
        await page.locator(`[id="axis-${color}"]`).selectOption({ label: colorLabel });
      }
      await expect(page.getByText(alternative.sku, { exact: true })).toBeVisible({ timeout: 15_000 });
      await expect(price(19)).toBeVisible({ timeout: 15_000 });
      await expect(price(37)).toHaveCount(0);

      const quote = page.waitForResponse((response) => {
        const req = response.request();
        if (req.method() !== 'POST') return false;
        if (!req.url().endsWith(native ? '/api/fn/product/storefront-buyer-quote' : '/api/graphql')) return false;
        const body = req.postDataJSON();
        return native
          ? body?.request?.pricing?.quantity === 2
          : body?.operationName === 'StorefrontProductPricing' && body.variables?.quantity === 2;
      }, { timeout: 20_000 });
      const [, reply] = await Promise.all([
        page.getByRole('button', { name: 'Increase quantity', exact: true }).click(),
        quote,
      ]);
      assert.equal(reply.status(), 200);
      if (native) {
        const request = reply.request().postDataJSON().request;
        assert.equal(request.variant_id, alternative.id);
        assert.deepEqual([...request.variant_ids].sort(), expectedIds);
      }
      const body = await reply.json();
      assert.equal(body.errors, undefined);
      const result = native ? body : body.data.storefrontPricingProduct;
      assert.equal(result.resolutionContext.quantity, 2);
      assert.deepEqual(result.variants.map(({ id }) => id).sort(), expectedIds);
      const line = result.variants.find(({ id }) => id === alternative.id);
      assert.equal(Number(line.effectivePrice.amount), 19);
      await expect(page.locator('#product-buyer-quantity')).toHaveValue('2');
      await expect(price(19)).toBeVisible();
      console.log(`capacity Chromium ${site}: last SKU $37, compatible SKU $19, re-quote at quantity 2 with 256 prices`);
    } catch (error) {
      const status = await page.locator('#product-buyer-status').textContent({ timeout: 500 }).catch(() => '(missing)');
      if (quoteDiagnostics.length) console.error("Native quote diagnostics:", JSON.stringify(quoteDiagnostics));
      failures.push(new Error(`${site} browser quote did not complete; buyer status: ${status}`, { cause: error }));
    } finally {
      await page.close();
    }
  }
  if (failures.length) throw new AggregateError(failures, "Mounted buyer quote checks failed");
} finally {
  await browser?.close();
  if (next.exitCode === null && next.signalCode === null) {
    const stopped = once(next, 'exit');
    next.kill();
    await stopped;
  }
}
