import assert from 'node:assert/strict';
import { test } from 'node:test';
import { isModuleRefreshCurrent } from './module-refresh.ts';

test('only the current request in the same mounted scope may publish', async () => {
  const scope = { tenantSlug: 'shop' };
  let activeScope = scope;
  let sequence = 0;
  const published = [];
  let finishOld;
  const old = new Promise((resolve) => {
    finishOld = resolve;
  });
  const request = ++sequence;
  const pending = old.then((value) => {
    if (isModuleRefreshCurrent(scope, activeScope, request, sequence)) {
      published.push(value);
    }
  });
  const newer = ++sequence;
  assert.equal(
    isModuleRefreshCurrent(scope, activeScope, newer, sequence),
    true
  );
  published.push('new');
  finishOld('old');
  await pending;
  assert.deepEqual(published, ['new']);

  activeScope = { tenantSlug: 'shop' };
  assert.equal(
    isModuleRefreshCurrent(scope, activeScope, newer, sequence),
    false
  );
  assert.equal(isModuleRefreshCurrent(scope, null, newer, sequence), false);
});
