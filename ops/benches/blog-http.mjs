import { setTimeout as sleep } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

const profiles = {
  smoke: [10, 5, 5],
  steady: [60, 50, 50],
  ramp: [1200, 1, 2000],
};
const catalogSizes = new Map([
  ['catalog-1m', 1_000_000], ['catalog-100m', 100_000_000],
  ['catalog-500m', 500_000_000], ['catalog-1b', 1_000_000_000],
]);
const posts = '/api/blog/posts';
const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;

export async function prepare(env) {
  if (!env.BENCH_URL) throw Error('Set BENCH_URL to the isolated benchmark origin');
  const url = new URL(env.BENCH_URL);
  if (url.href !== url.origin + '/' || !env.BENCH_TOKEN ||
      !(url.protocol === 'https:' || (url.protocol === 'http:' &&
        ['localhost', '127.0.0.1', '[::1]'].includes(url.hostname)))) {
    throw Error('Expected HTTPS or loopback HTTP origin and BENCH_TOKEN');
  }
  async function request(path, query, variables, diagnostics = false) {
    const headers = { authorization: 'Bearer ' + (diagnostics ? env.CACHE_TOKEN || env.BENCH_TOKEN : env.BENCH_TOKEN) };
    if (env.TENANT_SLUG) headers['x-tenant-slug'] = env.TENANT_SLUG;
    if (query) headers['content-type'] = 'application/json';
    const response = await fetch(new URL(path, url), {
      headers, redirect: 'error', signal: AbortSignal.timeout(5000),
      method: query ? 'POST' : 'GET', body: query ? JSON.stringify({ query, variables }) : undefined,
    });
    if (response.status !== 200) {
      await response.body?.cancel();
      throw Error('HTTP ' + response.status);
    }
    return response.json();
  }
  async function cache() {
    const result = await request('/api/graphql', 'query CacheHealth { cacheHealth { backend redisConfigured redisHealthy redisError } }', undefined, true);
    const health = result.data?.cacheHealth;
    if (result.errors?.length || health?.backend !== 'redis' ||
        health.redisConfigured !== true || health.redisHealthy !== true || health.redisError !== null) {
      throw Error('Live Redis cache required. Check cacheHealth and cache read permission');
    }
    // The host returns HTTP 200 for degraded readiness, including pending cache recovery.
    const readiness = await request('/health/ready');
    if (readiness.status !== 'ok') throw Error('Benchmark requires fully ready host');
    return health;
  }
  const workload = env.BENCH_WORKLOAD ?? 'blog';
  if (workload !== 'blog' && !catalogSizes.has(workload)) throw Error('Unknown BENCH_WORKLOAD');
  const before = await cache();
  if (workload !== 'blog') {
    return { workload, before, cache, ...await prepareCatalog(request, workload) };
  }
  const pages = [], ids = new Set(), authors = new Set();
  let cursor;
  for (let i = 0; i < 10; i++) {
    const path = posts + '?status=published&per_page=20' + (cursor ? '&after=' + encodeURIComponent(cursor) : '');
    const page = await request(path);
    if (!Array.isArray(page.items) || page.items.length !== 20) throw Error('Expected 20 posts per page');
    for (const item of page.items) {
      if (!uuid.test(item.id) || !uuid.test(item.author_id) || item.status !== 'published') throw Error('Invalid post');
      ids.add(item.id);
      authors.add(item.author_id);
    }
    pages.push({ path, items: page.items });
    cursor = page.next_cursor;
    if (Boolean(cursor) !== (i < 9)) throw Error('Expected exactly ten pages');
  }
  if (ids.size !== 200 || authors.size !== 10) throw Error('Expected 200 distinct posts by 10 authors');
  const details = pages.flatMap(page => page.items);
  async function read(i) {
    const group = Math.floor(i / 5);
    if (i % 5 === 4) {
      const { id, author_id } = details[group % details.length];
      const post = await request(posts + '/' + id);
      return post.id === id && post.author_id === author_id && post.status === 'published';
    }
    const page = pages[(group * 4 + i % 5) % pages.length];
    const result = await request(page.path);
    return Array.isArray(result.items) && result.items.length === 20 &&
      result.items.every((item, j) => item.id === page.items[j].id &&
        item.author_id === page.items[j].author_id && item.status === 'published');
  }
  if (!await read(4)) throw Error('Detail preflight failed');
  return { workload, read, before, cache };
}

async function prepareCatalog(request, workload) {
  const distributed = workload !== 'catalog-100m';
  const total = catalogSizes.get(workload);
  const perPage = 48;
  const last = Math.ceil(total / perPage);
  const pages = [1, 2, Math.ceil(last / 2), last];
  const listQuery = `query StorefrontProductCatalog($filter: StorefrontProductCatalogFilter!) {
    storefrontProductCatalog(filter: $filter) {
      total page perPage hasNext priceFilterAvailable
      items { id title handle primaryImage { url } priceFrom { amount currencyCode } }
    }
  }`;
  const detailQuery = `query StorefrontCommerceProduct($id: UUID!) {
    storefrontProduct(id: $id) { id translations { locale title handle } images { url }
      variants { id inventoryQuantity inStock }
    }
  }`;
  const filled = value => typeof value === 'string' && value.trim().length > 0;
  async function list(page) {
    const result = await request('/api/graphql', listQuery, { filter: { page, perPage, probePriceFilter: true } });
    const data = result.data?.storefrontProductCatalog;
    if (result.errors?.length || data?.total !== total || data.page !== page ||
        data.perPage !== perPage || data.hasNext !== (page < last) ||
        !Array.isArray(data.items) ||
        data.items.length !== Math.min(perPage, total - (page - 1) * perPage)) {
      throw Error(`Expected a valid storefront page from exactly ${total / 1_000_000} million visible products`);
    }
    if (![true, false, null].includes(data.priceFilterAvailable) || !data.items.every(item =>
      filled(item.title) && filled(item.handle) && filled(item.primaryImage?.url) &&
      typeof item.priceFrom?.amount === 'string' && /^\d+(?:\.\d+)?$/.test(item.priceFrom.amount) &&
      /^[A-Z]{3}$/.test(item.priceFrom.currencyCode))) {
      throw Error('Incomplete catalog card or missing price filter probe');
    }
    return data.items.map(item => item.id);
  }
  const samples = [];
  for (const page of pages) samples.push(await list(page));
  const ids = samples.flat();
  const known = new Set(ids);
  if (known.size !== ids.length || ids.some(id => !uuid.test(id))) {
    throw Error('Invalid or overlapping catalog pages');
  }
  async function read(index) {
    const slot = index % 5;
    if (slot === 4) {
      const id = ids[Math.floor(index / 5) % ids.length];
      const result = await request('/api/graphql', detailQuery, { id });
      const product = result.data?.storefrontProduct;
      return !result.errors?.length && product?.id === id &&
        product.translations?.some(t => filled(t.locale) && filled(t.title) && filled(t.handle)) &&
        product.images?.some(image => filled(image.url)) &&
        Array.isArray(product.variants) && product.variants.length > 0 &&
        product.variants.every(v => uuid.test(v.id) && Number.isInteger(v.inventoryQuantity) &&
          typeof v.inStock === 'boolean');
    }
    if (distributed && slot === 1) {
      // Coprime stride over interior pages, independent of request completion order.
      const page = 2 + (Math.floor(index / 5) * 7_919_123) % (last - 2);
      const current = await list(page);
      const fixed = pages.indexOf(page);
      if (fixed >= 0) return current.every((id, i) => id === samples[fixed][i]);
      return new Set(current).size === current.length &&
        current.every(id => uuid.test(id) && !known.has(id));
    }
    const current = await list(pages[slot]);
    return current.every((id, i) => id === samples[slot][i]);
  }
  if (!await read(4)) throw Error('Catalog detail preflight failed');
  const operations = [...pages.map(page => `page_${page}`), 'detail'];
  if (distributed) operations[1] = 'distributed_page';
  return { read, operations, catalog: { expected_visible: total, per_page: perPage,
    preflight_pages: pages, detail_pool_size: ids.length, distributed } };
}

function latency(samples) {
  samples.sort((a, b) => a - b);
  const percentile = p => samples[Math.ceil(samples.length * p) - 1] ?? null;
  return { p50_ms: percentile(.50), p95_ms: percentile(.95), p99_ms: percentile(.99) };
}

export function summarize({ samples, errors, dropped, lists, details, timings }, index) {
  const operations = timings && Object.fromEntries(Object.entries(timings).map(([name, times]) =>
    [name, { successes: times.length, ...latency(times) }]));
  return { start_s: index * 10, lists, details, errors, dropped, success_rps: samples.length / 10,
    ...latency(samples), ...(operations && { operations }) };
}

export function best(windows) {
  return windows.filter(w => !w.dropped && !Object.keys(w.errors).length && w.success_rps > 0)
    .sort((a, b) => b.success_rps - a.success_rps)[0] ?? null;
}

export function comparison(profile, windows) {
  const peak = best(windows);
  if (profile !== 'ramp' || windows.length !== profiles.ramp[0] / 10 || !peak ||
      windows.some(w => w.dropped)) return null;
  const reference = 1774;
  return {
    source: 'https://laravel.com/blog/laravel-rust-benchmark',
    laravel_rust_peak_rps: reference,
    rustok_peak_rps: peak.success_rps,
    difference_percent: Number(((peak.success_rps / reference - 1) * 100).toFixed(2)),
  };
}

export function arrivalSeconds(index, initial, slope) {
  return 2 * index / (initial + Math.sqrt(initial ** 2 + 2 * slope * index));
}

export async function run(profile, env = process.env) {
  if (!Object.hasOwn(profiles, profile)) throw Error('Choose smoke, steady or ramp');
  const [seconds, initial, target] = profiles[profile];
  const { workload, read, operations, catalog, before, cache } = await prepare(env);
  const bucket = () => ({
    timings: operations && Object.fromEntries(operations.map(name => [name, []])),
    samples: [], errors: {}, dropped: 0, lists: 0, details: 0 });
  const windows = Array.from({ length: seconds / 10 }, bucket);
  const tail = bucket();
  const completion = time => windows[Math.floor((time - start) / 10000)] ?? tail;
  const pending = new Set();
  let nextProbe = 30;
  let fatalError;
  const startedAt = new Date().toISOString();
  const start = performance.now();
  // Invert the integral of the linear arrival rate. Never wait for a response to schedule a slot.
  const slope = (target - initial) / seconds;
  const total = seconds * (initial + target) / 2;
  for (let i = 0; i < total; i++) {
    const due = arrivalSeconds(i, initial, slope);
    const window = windows[Math.floor(due / 10)];
    const deadline = start + due * 1000;
    while (performance.now() < deadline) await sleep(deadline - performance.now());
    if (fatalError) {
      await Promise.all(pending);
      throw fatalError;
    }
    if (due >= nextProbe) {
      nextProbe += 30;
      const probe = cache().catch(error => { fatalError = error; })
        .finally(() => pending.delete(probe));
      pending.add(probe);
    }
    const sent = performance.now();
    if (pending.size >= 512 || sent - deadline > 50) {
      window.dropped++;
      continue;
    }
    function record(time) {
      const result = completion(time);
      if (i % 5 === 4) result.details++;
      else result.lists++;
      return result;
    }
    const task = read(i).then(valid => {
      if (!valid) throw Error('bad response');
      const end = performance.now();
      const result = record(end);
      result.samples.push(end - sent);
      if (operations) result.timings[operations[i % operations.length]].push(end - sent);
    }).catch(error => {
      if (['HTTP 401', 'HTTP 403', 'HTTP 429'].includes(error.message)) {
        fatalError = Error(error.message + ' during load. Check reader permissions, token lifetime and stand quotas');
      }
      const key = /^HTTP \d{3}$/.test(error.message) ? error.message : error.name;
      const { errors } = record(performance.now());
      errors[key] = (errors[key] ?? 0) + 1;
    }).finally(() => pending.delete(task));
    pending.add(task);
  }
  await sleep(Math.max(0, start + seconds * 1000 - performance.now()));
  await Promise.all(pending);
  if (fatalError) throw fatalError;
  const elapsed = (performance.now() - start) / 1000;
  const after = await cache();
  const report = windows.map(summarize);
  const peak = best(report);
  const reference = workload === 'blog' ? comparison(profile, report) : null;
  const all = [...windows, tail];
  const times = all.flatMap(w => w.samples);
  const failed = all.reduce((n, w) => n + Object.values(w.errors).reduce((a, b) => a + b, 0), 0);
  const dropped = all.reduce((n, w) => n + w.dropped, 0);
  if (times.length + failed + dropped !== total) throw Error('Incomplete request accounting');
  const overall = { elapsed_s: elapsed, successes: times.length, failed, dropped,
    success_rps: times.length / elapsed, ...latency(times), max_ms: times.at(-1) ?? null };
  return { workload, profile, catalog, started_at: startedAt, overall, before, after, peak, reference, scheduled: total, windows: report, tail: { successes: tail.samples.length, errors: tail.errors } };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  run(process.argv[2] ?? 'smoke').then(report => {
    console.log(JSON.stringify(report, null, 2));
    if (!report.peak || Object.keys(report.tail.errors).length || report.windows.some(w => w.dropped || Object.keys(w.errors).length)) process.exitCode = 1;
  }).catch(error => {
    console.error(error.message);
    process.exitCode = 1;
  });
}
