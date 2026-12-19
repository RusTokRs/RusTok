import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  isModuleRefreshCurrent,
  readModuleOrchestration,
  reconcileModuleRegistry,
  requireAcknowledgedModuleRevisions
} from './module-refresh.ts';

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

test('completion polls read the installed projection after observing the build', async () => {
  let complete;
  let installed = ['previous'];
  let registryRead = false;
  const build = new Promise((resolve) => {
    complete = resolve;
  });
  const result = readModuleOrchestration(
    () => build,
    async () => {
      throw new Error('history unavailable');
    },
    async () => {
      registryRead = true;
      return installed.map((slug) => ({ moduleSlug: slug }));
    },
    async () => installed
  );
  assert.equal(registryRead, false);
  installed = ['updated'];
  complete(null);
  const { build: observation, history, modules } = await result;
  assert.deepEqual(observation, { status: 'fulfilled', value: null });
  assert.equal(history.status, 'rejected');
  assert.deepEqual(modules, {
    status: 'fulfilled',
    value: [[{ moduleSlug: 'updated' }], ['updated']]
  });
});

test('a failed composition projection is not a confirmed empty installation', async () => {
  const { build, modules } = await readModuleOrchestration(
    async () => null,
    async () => [],
    async () => [],
    async () => {
      throw new Error('installed state unavailable');
    }
  );
  assert.equal(build.status, 'fulfilled');
  assert.equal(modules.status, 'rejected');
});

test('registry reconciliation preserves newer lifecycle state without retaining deleted rows', () => {
  const old = {
    moduleSlug: 'forum',
    enabled: false,
    lifecycleRevision: 3,
    version: '1.0.0'
  };
  const changed = { ...old, enabled: true, lifecycleRevision: 4 };
  const updated = { ...old, version: '1.1.0' };
  const added = { ...old, moduleSlug: 'blog' };
  assert.deepEqual(
    reconcileModuleRegistry(
      [changed, { ...old, moduleSlug: 'removed' }],
      [updated, added]
    ),
    [{ ...changed, version: '1.1.0' }, added]
  );
  const newer = { ...updated, lifecycleRevision: 5 };
  assert.deepEqual(reconcileModuleRegistry([changed], [newer]), [newer]);
});

test('acknowledged toggle rejects a stale registry without inventing effective state', () => {
  const acknowledged = new Map([['forum', 4]]);
  const row = { moduleSlug: 'forum', enabled: false, lifecycleRevision: 3 };
  assert.throws(() => requireAcknowledgedModuleRevisions([row], acknowledged));
  const effective = [{ ...row, lifecycleRevision: 4 }];
  assert.equal(
    requireAcknowledgedModuleRevisions(effective, acknowledged),
    effective
  );
  assert.deepEqual(requireAcknowledgedModuleRevisions([], acknowledged), []);
});
