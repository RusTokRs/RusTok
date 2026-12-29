import { test } from 'node:test';
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { arrivalSeconds, best, comparison, prepare, run, summarize } from './blog-http.mjs';

test('rejects faster windows with failures or generator drops', () => {
  const valid = summarize({ samples: [10, 1, 3], errors: {}, dropped: 0 }, 1);
  assert.equal(valid.p50_ms, 3);
  assert.equal(valid.p99_ms, 10);
  const bad = [{ ...valid, success_rps: 9, errors: { 'HTTP 429': 1 } },
    { ...valid, success_rps: 10, dropped: 1 }];
  assert.equal(best(bad), null);
  assert.equal(best([...bad, valid]), valid);
});

test('HTTP smoke checks Redis, cursor traversal, response identity and traffic mix', async t => {
  const authors = Array.from({ length: 10 }, () => randomUUID());
  const rows = Array.from({ length: 200 }, (_, i) =>
    ({ id: randomUUID(), author_id: authors[i % 10], status: 'published' }));
  let healthy = false, wrong = false, redisError = null, status = 'ok';
  t.mock.method(globalThis, 'fetch', async (url, req) => {
    const { pathname, searchParams } = url;
    const cache = pathname === '/api/graphql';
    assert.equal(req.headers.authorization, cache ? 'Bearer cache' : 'Bearer reader');
    if (cache) {
      return Response.json({ data: { cacheHealth: { backend: 'redis', redisConfigured: true, redisHealthy: healthy, redisError } } });
    } else if (pathname === '/health/ready') {
      return Response.json({ status });
    } else if (pathname === '/api/blog/posts') {
      const offset = Number(searchParams.get('after')?.split('+')[1] ?? 0);
      return Response.json({ items: rows.slice(offset, offset + 20),
        next_cursor: offset < 180 ? 'page+' + (offset + 20) : null });
    } else {
      return Response.json(wrong ? rows[1] : rows.find(row => pathname.endsWith('/' + row.id)));
    }
  });
  const env = { BENCH_URL: 'http://localhost', BENCH_TOKEN: 'reader', CACHE_TOKEN: 'cache' };
  await assert.rejects(prepare(env), /Redis/);
  healthy = true;
  redisError = 'recovery pending';
  await assert.rejects(prepare(env), /Redis/);
  redisError = null;
  status = 'degraded';
  await assert.rejects(prepare(env), /fully ready/);
  status = 'ok';
  wrong = true;
  await assert.rejects(prepare(env), /Detail/);
  wrong = false;
  const original = rows[1];
  rows[1] = rows[0];
  await assert.rejects(prepare(env), /distinct posts/);
  rows[1] = original;
  const { peak, overall } = await run('smoke', env);
  assert.equal(overall.successes, 50);
  assert.equal(overall.failed + overall.dropped, 0);
  assert.equal(peak.lists, 40);
  assert.equal(peak.details, 10);
  assert.equal(peak.success_rps, 5);
});

test('linear ramp schedules exactly 1,200,600 slots across 120 windows', () => {
  const slope = 1999 / 1200;
  const counts = Array(120).fill(0);
  let last = -1;
  for (let i = 0; i < 1200600; i++) {
    const due = arrivalSeconds(i, 1, slope);
    assert.ok(due > last && due < 1200);
    counts[Math.floor(due / 10)]++;
    last = due;
  }
  assert.equal(counts[0], 94);
  assert.equal(counts.at(-1), 19916);
  assert.equal(arrivalSeconds(1200600, 1, slope), 1200);
});

test('comparison requires the whole ramp and no dropped arrivals', () => {
  const windows = Array.from({ length: 120 }, () => ({ errors: {}, dropped: 0, success_rps: 887 }));
  assert.equal(comparison('steady', windows), null);
  assert.equal(comparison('ramp', windows.slice(1)), null);
  assert.equal(comparison('ramp', windows).difference_percent, -50);
  windows[0].dropped++;
  assert.equal(comparison('ramp', windows), null);
});

for (const [workload, size, middle, last] of [
  ['catalog-1m', 1_000_000, 10417, 20834],
  ['catalog-100m', 100_000_000, 1041667, 2083334],
  ['catalog-500m', 500_000_000, 5208334, 10416667],
  ['catalog-1b', 1_000_000_000, 10416667, 20833334],
]) test(`${workload} validates visible rows, final partial page and GraphQL errors`, async t => {
  const env = { BENCH_URL: 'http://localhost', BENCH_TOKEN: 'reader', CACHE_TOKEN: 'cache',
    BENCH_WORKLOAD: workload };
  const pages = new Map();
  let total = 999_999;
  let partial = false;
  const variant = { id: randomUUID(), inventoryQuantity: 0, inStock: false };
  const translation = { locale: 'en', title: 'Test', handle: 'test' };
  const image = { url: '/test.jpg' };
  t.mock.method(globalThis, 'fetch', async (url, req) => {
    if (url.pathname === '/health/ready') return Response.json({ status: 'ok' });
    const { query, variables } = JSON.parse(req.body);
    if (query.includes('cacheHealth')) {
      assert.equal(req.headers.authorization, 'Bearer cache');
      return Response.json({ data: { cacheHealth: {
        backend: 'redis', redisHealthy: true, redisConfigured: true, redisError: null,
      } } });
    }
    assert.equal(req.headers.authorization, 'Bearer reader');
    if (variables.id) {
      assert.match(query, /inventoryQuantity/);
      return Response.json({ data: { storefrontProduct: {
        id: variables.id, translations: [translation], images: [image], variants: [variant],
      } } });
    }
    assert.equal(variables.filter.probePriceFilter, true);
    const { page, perPage } = variables.filter;
    assert.equal(perPage, 48);
    if (!pages.has(page)) pages.set(page, Array.from({ length: page === last ? size % 48 : 48 },
      () => ({ id: randomUUID(), ...translation, primaryImage: image,
        priceFrom: { amount: '0.00', currencyCode: 'USD' } })));
    return Response.json({
      errors: partial ? [{ message: 'price unavailable' }] : undefined,
      data: { storefrontProductCatalog: { priceFilterAvailable: false, page, perPage, total, hasNext: page < last, items: pages.get(page) } },
    });
  });
  await assert.rejects(prepare(env), /million visible/);
  total = size;
  const { read } = await prepare(env);
  assert.deepEqual([...pages.keys()], [1, 2, middle, last]);
  for (let i = 0; i < 5; i++) assert.equal(await read(i), true);
  if (workload !== 'catalog-100m') {
    assert.equal(await read(6), true);
    const nextPage = size === 1_000_000 ? 2965 : 7919125;
    assert.ok(pages.has(nextPage));
    pages.get(nextPage)[0] = pages.get(1)[0];
    assert.equal(await read(6), false);
  }
  variant.inventoryQuantity = null;
  assert.equal(await read(4), false);
  for (const amount of [null, '-1', 'NaN', '']) {
    pages.get(1)[0].priceFrom.amount = amount;
    await assert.rejects(read(0), /Incomplete/);
  }
  pages.get(1)[0].priceFrom.amount = '1.25';
  image.url = '';
  await assert.rejects(read(0), /Incomplete/);
  partial = true;
  await assert.rejects(read(0), /million visible/);
});

test('catalog latency separates deep pages from details and empty samples', () => {
  const { operations } = summarize({ samples: [1, 20, 30],
    timings: { page_2083334: [30, 20], detail: [1], page_1: [] } }, 0);
  assert.equal(operations.page_2083334.p95_ms, 30);
  assert.equal(operations.detail.p95_ms, 1);
  assert.equal(operations.page_1.successes, 0);
  assert.equal(operations.page_1.p50_ms, null);
});
