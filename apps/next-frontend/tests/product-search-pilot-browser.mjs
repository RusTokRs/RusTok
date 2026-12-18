/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok, licensed under the Business Source License 1.1
 * with RusTok Additional Use Grant. See the LICENSE file in the project root.
 */

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium, expect } from '@playwright/test';

// Invoked only by the disposable PostgreSQL server test. No route is mocked.
const [api, host, title, fixture] = process.argv.slice(2);
const { color, size, red, small, large } = JSON.parse(fixture);
const upstream = new URL(api);
assert.equal(upstream.hostname, '127.0.0.1');
assert.equal(upstream.protocol, 'http:');
assert.equal(host, 'catalog-pilot.localhost');

const socket = createServer().listen(0, '127.0.0.1');
await once(socket, 'listening');
const { port } = socket.address();
await new Promise((resolve, reject) => socket.close((error) => error ? reject(error) : resolve()));
const localOrigin = `http://127.0.0.1:${port}`;
const browserOrigin = `http://${host}:${port}`;
const next = spawn(process.execPath, [
  'node_modules/next/dist/bin/next', 'dev', '--hostname', '127.0.0.1', '--port', String(port),
], {
  env: {
    // Do not inherit real storefront or proxy settings.
    PATH: process.env.PATH,
    HOME: process.env.HOME,
    NEXT_TELEMETRY_DISABLED: '1',
    RUSTOK_API_URL: api,
    NEXT_PUBLIC_TENANT_SLUG: 'catalog-pilot',
    RUSTOK_STOREFRONT_WEB_HOSTS: host,
  },
  stdio: ['ignore', process.stderr, process.stderr],
});
const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
const phases = input[Symbol.asyncIterator]();
let browser;
let closing = false;
input.once('close', () => {
  if (!closing) {
    next.kill();
    void browser?.close();
  }
});

async function expectSearch(page, query, selections = [], link) {
  const params = new URLSearchParams({
    scope: 'catalog', q: query, sku_facets: [color, size].join(','),
    sku_axes: selections.map(([axis, option]) => `${axis}:${option}`).join(','),
  });
  const reply = page.waitForResponse((response) => {
    const request = response.request();
    if (response.url() !== `${browserOrigin}/api/graphql` || request.method() !== 'POST') return false;
    const body = request.postDataJSON();
    if (body?.operationName !== 'StorefrontProductCatalog' || body.variables?.input?.query !== query) return false;
    const terms = body.variables.input.axisValues.map(({ attributeId, optionId }) => [attributeId, optionId]);
    return JSON.stringify(terms.toSorted()) === JSON.stringify(selections.toSorted());
  }, { timeout: 30_000 });
  const navigation = link ? link.click() : page.goto(`${browserOrigin}/en/search?${params}`);
  const [document, response] = await Promise.all([navigation, reply]).catch(async (error) => {
    const state = await page.locator('main').innerText({ timeout: 1000 }).catch(() => '(no main element)');
    throw new Error(`Catalog browser did not complete ${query}: ${state.slice(0, 500)}`, { cause: error });
  });
  if (document) assert.equal(document.status(), 200);
  assert.equal(response.status(), 200, await response.text());
  assert.equal(response.headers()['cache-control'], 'private, no-store');
  return response.json();
}

try {
  let ready = false;
  for (let attempt = 0; attempt < 120 && !ready; attempt++) {
    assert.equal(next.exitCode, null, 'Next stopped before startup');
    try {
      // Use a static, deliberately unadmitted request to check the listener
      // without compiling the storefront route twice.
      const response = await fetch(localOrigin, { signal: AbortSignal.timeout(2500) });
      assert.equal(response.status, 421);
      ready = true;
    } catch {
      await delay(500);
    }
  }
  assert.ok(ready, 'Next did not start');
  browser = await chromium.launch({
    executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE || undefined,
    args: [`--host-resolver-rules=MAP ${host} 127.0.0.1`, '--no-proxy-server'],
  });
  const page = await browser.newPage({ locale: 'en-US' });
  page.on('pageerror', (error) => console.error(error.message));
  page.on('console', (event) => {
    if (event.type() === 'error') console.error(event.text());
  });
  const crossSite = await page.request.post(`${browserOrigin}/api/graphql`, {
    headers: { origin: 'http://other.localhost', 'sec-fetch-site': 'cross-site' },
    data: { query: '{ __typename }' },
  });
  assert.equal(crossSite.status(), 403, 'the original browser origin must still be checked');

  const hit = await expectSearch(page, 'copper');
  assert.equal(hit.errors, undefined);
  assert.equal(hit.data.storefrontProductCatalogSearch.total, 1);
  await expect(page.getByRole('link', { name: title, exact: true })).toBeVisible();
  const redLink = page.getByRole('link', { name: 'Red (1)', exact: true });
  await expect(redLink).toBeVisible();
  const redReply = await expectSearch(page, 'copper', [[color, red]], redLink);
  assert.equal(redReply.data.storefrontProductCatalogSearch.total, 1);
  const smallLink = page.getByRole('link', { name: 'Small (1)', exact: true });
  const sameSku = await expectSearch(page, 'copper', [[color, red], [size, small]], smallLink);
  assert.equal(sameSku.data.storefrontProductCatalogSearch.total, 1);
  await expect(page.getByRole('link', { name: title, exact: true })).toBeVisible();

  const crossed = await expectSearch(page, 'copper', [[color, red], [size, large]]);
  assert.equal(crossed.data.storefrontProductCatalogSearch.total, 0);
  await expect(page.getByText('No results', { exact: true })).toBeVisible();
  await expect(page.getByRole('link', { name: 'Blue (1)', exact: true })).toBeVisible();
  await expect(page.getByRole('link', { name: 'Small (1)', exact: true })).toBeVisible();


  const empty = await expectSearch(page, 'jellyfish');
  assert.equal(empty.errors, undefined);
  assert.equal(empty.data.storefrontProductCatalogSearch.total, 0);
  await expect(page.getByText('No results', { exact: true })).toBeVisible();
  process.stdout.write('fresh\n');
  assert.deepEqual(await phases.next(), { value: 'stale', done: false });

  const stale = await expectSearch(page, 'copper', [[color, red], [size, large]]);
  assert.equal(stale.data?.storefrontProductCatalogSearch ?? null, null);
  assert.equal(stale.errors?.[0]?.message, 'Product search is temporarily unavailable');
  await expect(page.getByRole('alert').filter({ hasText: 'Search is temporarily unavailable' })).toBeVisible();
  await expect(page.getByText(title, { exact: true })).toHaveCount(0);
  await expect(page.getByText('No results', { exact: true })).toHaveCount(0);
  await expect(page.getByRole('link', { name: 'Blue (1)', exact: true })).toHaveCount(0);
  await expect(page.getByRole('link', { name: 'Small (1)', exact: true })).toHaveCount(0);
  process.stdout.write('stale\n');
} finally {
  closing = true;
  input.close();
  await browser?.close();
  if (next.exitCode === null && next.signalCode === null) {
    const stopped = once(next, 'exit');
    next.kill();
    await stopped;
  }
}
