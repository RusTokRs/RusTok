import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createWorkspaceCommandGate } from './workspace-command.ts';
import {
  admitsModuleCommand,
  isModuleRefreshCurrent,
  moduleOrchestrationAvailability,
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
  assert.throws(() =>
    requireAcknowledgedModuleRevisions([row], [{ slug: 'forum' }], acknowledged)
  );
  const effective = [{ ...row, lifecycleRevision: 4 }];
  assert.equal(
    requireAcknowledgedModuleRevisions(
      effective,
      [{ slug: 'forum' }],
      acknowledged
    ),
    effective
  );
  assert.deepEqual(
    requireAcknowledgedModuleRevisions([], [], acknowledged),
    []
  );
  assert.throws(() =>
    requireAcknowledgedModuleRevisions([], [{ slug: 'forum' }], acknowledged)
  );
  // The same mounted floor still rejects a stale later poll.
  assert.throws(() =>
    requireAcknowledgedModuleRevisions([row], [{ slug: 'forum' }], acknowledged)
  );
});

test('malformed owner lifecycle revisions never establish a usable projection', () => {
  for (const lifecycleRevision of [
    -1,
    Number.NaN,
    Number.MAX_SAFE_INTEGER + 1
  ]) {
    assert.throws(() =>
      requireAcknowledgedModuleRevisions(
        [{ moduleSlug: 'forum', lifecycleRevision }],
        [{ slug: 'forum' }],
        new Map()
      )
    );
  }
});

test('tenant registry remains actionable when host-global build reads are forbidden', async () => {
  const rejectHostRead = async () => {
    throw new Error('Host-global read authority is required');
  };
  const observed = await readModuleOrchestration(
    rejectHostRead,
    rejectHostRead,
    async () => [{ moduleSlug: 'forum' }],
    async () => ['forum']
  );
  const state = moduleOrchestrationAvailability(observed);
  assert.deepEqual(state, {
    tenantStateKnown: true,
    activeBuildKnown: false,
    buildHistoryKnown: false
  });
  const command = {
    tenantKnown: state.tenantStateKnown,
    buildKnown: state.activeBuildKnown,
    active: false
  };
  assert.equal(admitsModuleCommand(command, 'tenant'), true);
  assert.equal(admitsModuleCommand(command, 'platform'), false);
});

test('platform commands require composition and confirmed idle build, not build history', () => {
  for (const tenantKnown of [false, true]) {
    for (const buildKnown of [false, true]) {
      for (const active of [false, true]) {
        const observation = { tenantKnown, buildKnown, active };
        assert.equal(admitsModuleCommand(observation, 'tenant'), tenantKnown);
        assert.equal(
          admitsModuleCommand(observation, 'platform'),
          tenantKnown && buildKnown && !active
        );
      }
    }
  }
  const unavailableHistory = moduleOrchestrationAvailability({
    build: { status: 'fulfilled', value: null },
    history: { status: 'rejected', reason: new Error('unavailable') },
    modules: { status: 'fulfilled', value: [] }
  });
  assert.equal(unavailableHistory.buildHistoryKnown, false);
  assert.equal(unavailableHistory.activeBuildKnown, true);
  assert.equal(unavailableHistory.tenantStateKnown, true);
});

test('failed tenant reconciliation blocks tenant writes even with an idle platform', () => {
  const state = moduleOrchestrationAvailability({
    build: { status: 'fulfilled', value: null },
    history: { status: 'fulfilled', value: [] },
    modules: { status: 'rejected', reason: new Error('stale registry') }
  });
  const observation = {
    tenantKnown: state.tenantStateKnown,
    buildKnown: state.activeBuildKnown,
    active: false
  };
  assert.equal(admitsModuleCommand(observation, 'tenant'), false);
  assert.equal(admitsModuleCommand(observation, 'platform'), false);
});

test('workspace write gate serializes every command until reconciliation releases it', () => {
  const scope = {};
  const gate = createWorkspaceCommandGate();
  assert.equal(gate.acquire(scope, {}), null);
  const lease = gate.acquire(scope, scope);
  assert.ok(lease);
  assert.equal(gate.isBusy(), true);
  assert.equal(gate.acquire(scope, scope), null);
  assert.equal(gate.owns(lease, scope), true);
  assert.equal(gate.release(lease), true);
  assert.ok(gate.acquire(scope, scope));
});

test('late completion from a replaced workspace cannot release the newer lease', () => {
  const scope = {};
  const gate = createWorkspaceCommandGate();
  const previous = gate.acquire(scope, scope);
  gate.reset();
  const current = gate.acquire(scope, scope);
  assert.ok(current);
  assert.equal(gate.owns(previous, scope), false);
  assert.equal(gate.release(previous), false);
  assert.equal(gate.owns(current, scope), true);
  assert.equal(gate.release(current), true);
});
