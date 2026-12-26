import test from 'node:test';
import assert from 'node:assert/strict';
import {
  homepageOperationKey,
  homepageOperationSlot,
  clearHomepageOperation
} from './homepage-retry-identity.ts';

test('exact retry retains key; changed intent rotates; late response cannot settle newer intent', () => {
  const slot = homepageOperationSlot('session-a', 'tenant-a', 'assignment');
  const first = homepageOperationKey(slot, 'rev=4;page=a');
  assert.equal(homepageOperationKey(slot, 'rev=4;page=a'), first);
  const second = homepageOperationKey(slot, 'rev=4;page=b');
  assert.notEqual(second, first);
  clearHomepageOperation(slot, first);
  assert.equal(homepageOperationKey(slot, 'rev=4;page=b'), second);
  clearHomepageOperation(slot, second);
  assert.notEqual(homepageOperationKey(slot, 'rev=4;page=b'), second);
});

test('browser journal survives reload, isolates session/tenant/operation, refuses corrupt record', () => {
  const values = new Map();
  globalThis.window = {
    sessionStorage: {
      getItem: (key) => values.get(key) ?? null,
      setItem: (key, value) => values.set(key, value),
      removeItem: (key) => values.delete(key)
    }
  };
  try {
    const slot = homepageOperationSlot('session-a', 'tenant-a', 'web-routing');
    const key = homepageOperationKey(slot, 'rev=5;segment=store');
    assert.equal(JSON.parse(values.get(slot)).key, key);
    assert.equal(homepageOperationKey(slot, 'rev=5;segment=store'), key);
    for (const other of [
      homepageOperationSlot('session-b', 'tenant-a', 'web-routing'),
      homepageOperationSlot('session-a', 'tenant-b', 'web-routing'),
      homepageOperationSlot('session-a', 'tenant-a', 'assignment')
    ])
      assert.notEqual(homepageOperationKey(other, 'rev=5;segment=store'), key);
    values.set(slot, '{"intent":"unknown","key":"broken"}');
    assert.throws(() => homepageOperationKey(slot, 'rev=5;segment=store'));
    assert.throws(() => homepageOperationSlot(null, 'tenant-a', 'assignment'));
  } finally {
    delete globalThis.window;
  }
});
