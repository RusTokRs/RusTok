/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */
import test from 'node:test';
import assert from 'node:assert/strict';
import {
  beginCatalogBatch,
  browserCatalogBatch,
  catalogBlocksProduct,
  catalogStorageKey,
  decodeCatalogBatch,
  firstPending,
  productWriteLockName,
  resumeCatalogBatch,
  settleCatalogItem,
  withProductWriteLock
} from './catalog-batch.ts';
import {
  browserProductWriteJournal,
  pendingEditorWrites
} from './write-journal.ts';
import { ProductWriteAttempt } from './write-attempt.ts';

const scope = {
  tenantId: '11111111-1111-1111-1111-111111111111',
  actorId: '22222222-2222-2222-2222-222222222222'
};
const ids = [
  '33333333-3333-3333-3333-333333333333',
  '44444444-4444-4444-4444-444444444444',
  '55555555-5555-5555-5555-555555555555'
];
const confirmed = (id) => ({
  status: 'confirmed',
  value: { id, revision: null }
});
const unknown = { status: 'unknown', message: 'Lost response' };

function browser(t) {
  const oldWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  const oldNavigator = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
  const records = new Map();
  const locks = new Set();
  const win = {
    isSecureContext: true,
    location: { href: 'https://admin.example/dashboard/product?page=2' },
    history: {
      state: { __NA: true },
      replaceState(_state, _title, url) {
        win.location.href = url.href;
      }
    },
    localStorage: {
      get length() {
        return records.size;
      },
      key: (i) => [...records.keys()][i] ?? null,
      getItem: (k) => records.get(k) ?? null,
      setItem: (k, v) => records.set(k, v)
    }
  };
  const navigator = {
    locks: {
      async request(name, _options, work) {
        if (locks.has(name)) return work(null);
        locks.add(name);
        try {
          return await work({ name });
        } finally {
          locks.delete(name);
        }
      }
    }
  };
  Object.defineProperty(globalThis, 'window', {
    configurable: true,
    value: win
  });
  Object.defineProperty(globalThis, 'navigator', {
    configurable: true,
    value: navigator
  });
  t.after(() => {
    if (oldWindow) Object.defineProperty(globalThis, 'window', oldWindow);
    else delete globalThis.window;
    if (oldNavigator)
      Object.defineProperty(globalThis, 'navigator', oldNavigator);
    else delete globalThis.navigator;
  });
  return { win, records, locks };
}

test('partial batch reload resumes exact suffix and never repeats confirmed or rejected items', async (t) => {
  const { win } = browser(t);
  let driver = browserCatalogBatch(scope);
  const batch = beginCatalogBatch(scope, 'ru', 'DELETE', [...ids].reverse());
  driver.write(batch, null);
  const calls = [];
  const send = async (saved, item) => {
    calls.push([saved.locale, item.id, item.key]);
    return item.id === ids[0] ? confirmed(item.id) : unknown;
  };
  assert.equal(
    await resumeCatalogBatch(
      driver,
      batch,
      send,
      () => true,
      () => {}
    ),
    'Lost response'
  );
  assert.deepEqual(
    driver.read().items.map((i) => i.state),
    ['confirmed', 'pending', 'pending']
  );
  win.location.href = 'https://admin.example/dashboard/product?page=4';
  driver = browserCatalogBatch(scope);
  const restored = driver.read();
  assert.equal(restored.documentIntent, batch.documentIntent);
  assert.equal(firstPending(restored).key, batch.items[1].key);
  await resumeCatalogBatch(
    driver,
    restored,
    async (saved, item) => {
      calls.push([saved.locale, item.id, item.key]);
      return item.id === ids[1]
        ? { status: 'rejected', code: 'PRODUCT_CONFLICT', message: 'Conflict' }
        : confirmed(item.id);
    },
    () => true,
    () => {}
  );
  assert.deepEqual(
    calls.map((c) => c[1]),
    [ids[0], ids[1], ids[1], ids[2]]
  );
  assert.equal(calls[1][2], calls[2][2]);
  assert.ok(calls.every((c) => c[0] === 'ru'));
  const terminal = driver.read();
  assert.deepEqual(
    terminal.items.map((i) => i.state),
    ['confirmed', 'rejected', 'confirmed']
  );
  const fresh = beginCatalogBatch(scope, 'en', 'ARCHIVED', [ids[1]], terminal);
  driver.write(fresh, terminal);
  assert.equal(fresh.documentIntent, batch.documentIntent);
  assert.notEqual(fresh.intent, batch.intent);
  assert.notEqual(fresh.items[0].key, batch.items[1].key);
});

test('wrong target, stale authority, missing storage, and out-of-order settlement fail closed', async (t) => {
  const { records } = browser(t);
  const driver = browserCatalogBatch(scope);
  const batch = beginCatalogBatch(scope, 'en', 'DELETE', ids);
  assert.throws(() =>
    beginCatalogBatch(scope, 'en', 'DELETE', [ids[0], ids[0]])
  );
  assert.throws(() =>
    settleCatalogItem(batch, batch.items[1].key, 'confirmed')
  );
  assert.throws(() =>
    decodeCatalogBatch(
      JSON.stringify({
        ...batch,
        items: [{ ...batch.items[0], state: ['pending'] }]
      }),
      scope
    )
  );
  driver.write(batch, null);
  await resumeCatalogBatch(
    driver,
    batch,
    async () => confirmed(ids[1]),
    () => true,
    () => {}
  );
  assert.deepEqual(driver.read(), batch);
  let current = true;
  await assert.rejects(
    resumeCatalogBatch(
      driver,
      batch,
      async (_, item) => {
        current = false;
        return confirmed(item.id);
      },
      () => current,
      () => {}
    )
  );
  assert.deepEqual(driver.read(), batch);
  records.delete(catalogStorageKey(scope));
  assert.throws(() => driver.read(), /recovery is unavailable/);
});

test('catalog and editor use the same scope lock and pending-target admission', async (t) => {
  const { win, locks } = browser(t);
  const driver = browserCatalogBatch(scope);
  const batch = beginCatalogBatch(scope, 'en', 'DELETE', [ids[0]]);
  await withProductWriteLock(scope, async () => {
    assert.ok(locks.has(productWriteLockName(scope)));
    await assert.rejects(
      withProductWriteLock(scope, async () =>
        assert.fail('second tab admitted')
      )
    );
    driver.write(batch, null);
  });
  assert.ok(catalogBlocksProduct(scope, ids[0], win.localStorage));
  assert.ok(!catalogBlocksProduct(scope, ids[1], win.localStorage));
  win.location.href = 'https://admin.example/dashboard/product/' + ids[0];
  const blocked = browserProductWriteJournal(scope, ids[0]);
  let calls = 0;
  await new ProductWriteAttempt(blocked).execute(
    'delete',
    { scope, id: ids[0] },
    async () => {
      calls++;
      return confirmed(ids[0]);
    }
  );
  assert.equal(calls, 0);
  assert.equal(blocked.read(), null);
  win.location.href = 'https://admin.example/dashboard/product/' + ids[1];
  const open = browserProductWriteJournal(scope, ids[1]);
  await new ProductWriteAttempt(open).execute(
    'delete',
    { scope, id: ids[1] },
    async () => unknown
  );
  assert.ok(pendingEditorWrites(scope, new Set([ids[1]])));
  assert.ok(!pendingEditorWrites(scope, new Set([ids[2]])));
});
