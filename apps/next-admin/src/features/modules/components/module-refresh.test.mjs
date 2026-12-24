import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createWorkspaceCommandGate } from './workspace-command.ts';
import {
  governanceCommandIdentity,
  governanceConfirmationIdentity,
  governanceDetailEvidence,
  requireGovernanceReceipt,
  requireGovernanceStatus
} from './detail/governance-contract.ts';
import {
  admitsModuleCommand,
  isModuleRefreshCurrent,
  marketplaceDetailForScope,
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

const governancePolicy = {
  key: 'reject',
  reasonRequired: true,
  reasonCodeRequired: true,
  reasonCodes: ['other', 'security'],
  destructive: true
};
const governanceCommand = {
  action: 'reject',
  expectedRequestRevision: 7,
  slug: 'forum',
  requestId: 'request',
  version: '2.0.0',
  dryRun: false,
  reason: 'reviewed reason',
  reasonCode: 'security',
  newOwnerUserId: ''
};
const governanceStatus = {
  request_id: 'request',
  revision: 7,
  attachmentRevision: 1,
  slug: 'forum',
  version: '2.0.0',
  status: 'validated',
  accepted: true,
  warnings: [],
  errors: [],
  approvalOverrideRequired: false,
  approvalPublisherId: null,
  approvalOverrideReasonCodes: [],
  governanceActions: [governancePolicy]
};
const governanceReceipt = {
  action: 'reject',
  dry_run: false,
  accepted: true,
  request_id: 'request',
  status: 'rejected',
  resultingRequestRevision: 8,
  slug: 'forum',
  version: '2.0.0',
  warnings: [],
  errors: []
};

test('governance replay identity binds the reviewed revision and excludes unrelated fields', () => {
  const validate = { ...governanceCommand, action: 'validate' };
  assert.notEqual(
    governanceCommandIdentity({
      ...validate,
      expectedRequestRevision: 7,
      retryRejected: false
    }),
    governanceCommandIdentity({
      ...validate,
      expectedRequestRevision: 7,
      retryRejected: true
    })
  );
  assert.notEqual(
    governanceCommandIdentity({
      ...validate,
      expectedRequestRevision: 7,
      retryRejected: true
    }),
    governanceCommandIdentity({
      ...validate,
      expectedRequestRevision: 8,
      retryRejected: true
    })
  );
  assert.notEqual(
    governanceCommandIdentity({
      ...governanceCommand,
      expectedRequestRevision: 7
    }),
    governanceCommandIdentity({
      ...governanceCommand,
      expectedRequestRevision: 8
    })
  );
  assert.equal(
    governanceCommandIdentity(validate),
    governanceCommandIdentity({
      ...validate,
      reason: 'ignored',
      newOwnerUserId: 'ignored'
    })
  );
  assert.notEqual(
    governanceCommandIdentity(governanceCommand),
    governanceCommandIdentity({ ...governanceCommand, dryRun: true })
  );
  assert.notEqual(
    governanceCommandIdentity(governanceCommand),
    governanceCommandIdentity({ ...governanceCommand, requestId: 'other' })
  );
  assert.notEqual(
    governanceConfirmationIdentity(governanceCommand, 7, governancePolicy),
    governanceConfirmationIdentity(governanceCommand, 8, governancePolicy)
  );
  assert.notEqual(
    governanceConfirmationIdentity(governanceCommand, 7, governancePolicy),
    governanceConfirmationIdentity(governanceCommand, 7, {
      ...governancePolicy,
      destructive: false
    })
  );
  assert.equal(
    governanceConfirmationIdentity(governanceCommand, 7, governancePolicy),
    governanceConfirmationIdentity(governanceCommand, 7, {
      ...governancePolicy,
      reasonCodes: ['security', 'other']
    })
  );
});

test('governance status rejects stale, mismatched and malformed owner evidence', () => {
  assert.equal(
    requireGovernanceStatus(governanceStatus, 'request', 'forum', 7),
    governanceStatus
  );
  for (const invalid of [
    { ...governanceStatus, revision: 6 },
    { ...governanceStatus, revision: NaN },
    { ...governanceStatus, slug: 'other' },
    { ...governanceStatus, request_id: 'other' },
    {
      ...governanceStatus,
      governanceActions: [governancePolicy, governancePolicy]
    },
    {
      ...governanceStatus,
      governanceActions: [{ ...governancePolicy, destructive: 'false' }]
    }
  ])
    assert.throws(() =>
      requireGovernanceStatus(invalid, 'request', 'forum', 7)
    );
});

test('only an exact owner receipt settles a governance command', () => {
  assert.equal(
    requireGovernanceReceipt(governanceReceipt, governanceCommand),
    governanceReceipt
  );
  assert.throws(() =>
    requireGovernanceReceipt(
      { ...governanceReceipt, accepted: false },
      governanceCommand
    )
  );
  for (const invalid of [
    null,
    { ...governanceReceipt, action: 'approve' },
    { ...governanceReceipt, dry_run: true },
    { ...governanceReceipt, request_id: 'other' },
    { ...governanceReceipt, slug: 'other' },
    { ...governanceReceipt, version: 'other' },
    { ...governanceReceipt, accepted: 'true' },
    { ...governanceReceipt, warnings: null },
    { ...governanceReceipt, resultingRequestRevision: 9 },
    { ...governanceReceipt, resultingRequestRevision: undefined },
    { ...governanceReceipt, status: 'approved' }
  ])
    assert.throws(() => requireGovernanceReceipt(invalid, governanceCommand));
  const transfer = {
    ...governanceCommand,
    action: 'owner_transfer',
    requestId: null,
    version: ''
  };
  assert.equal(
    requireGovernanceReceipt(
      {
        ...governanceReceipt,
        action: 'owner_transfer',
        request_id: null,
        version: '',
        status: 'owner_transferred',
        resultingRequestRevision: undefined
      },
      transfer
    ).version,
    ''
  );
  const yank = { ...governanceCommand, action: 'yank', requestId: null };
  assert.equal(
    requireGovernanceReceipt(
      {
        ...governanceReceipt,
        action: 'yank',
        status: 'yanked',
        resultingRequestRevision: undefined
      },
      yank
    ).version,
    '2.0.0'
  );
});

test('enqueue confirms the reviewed revision, successor, or explicitly unknown legacy receipt', () => {
  const command = { ...governanceCommand, action: 'validate' };
  const receipt = {
    ...governanceReceipt,
    action: 'validate',
    status: 'validating'
  };
  for (const revision of [
    undefined,
    command.expectedRequestRevision,
    command.expectedRequestRevision + 1
  ]) {
    assert.equal(
      requireGovernanceReceipt(
        { ...receipt, resultingRequestRevision: revision },
        command
      ).status,
      'validating'
    );
  }
  for (const revision of [
    command.expectedRequestRevision - 1,
    command.expectedRequestRevision + 2,
    NaN,
    '8'
  ]) {
    assert.throws(() =>
      requireGovernanceReceipt(
        { ...receipt, resultingRequestRevision: revision },
        command
      )
    );
  }
});

test('owner transfer and release review bind exact catalog lifecycle facts', () => {
  const reviewed = {
    registryLifecycle: {
      ownerBinding: { revision: 7, owner: 'old-owner', updatedAt: 'original' },
      latestRelease: {
        revision: 7,
        version: '1.0.0',
        status: 'published',
        publishedAt: 'created',
        yankedAt: null
      }
    }
  };
  const changed = {
    registryLifecycle: {
      ownerBinding: { revision: 7, owner: 'new-owner', updatedAt: 'changed' },
      latestRelease: {
        ...reviewed.registryLifecycle.latestRelease,
        status: 'yanked',
        yankedAt: 'changed'
      }
    }
  };
  const aba = structuredClone(reviewed);
  aba.registryLifecycle.ownerBinding.revision = 9;
  aba.registryLifecycle.latestRelease.revision = 9;
  assert.notEqual(
    governanceDetailEvidence(reviewed, 'owner_transfer'),
    governanceDetailEvidence(aba, 'owner_transfer')
  );
  assert.notEqual(
    governanceDetailEvidence(reviewed, 'yank'),
    governanceDetailEvidence(aba, 'yank')
  );
  assert.notEqual(
    governanceDetailEvidence(reviewed, 'owner_transfer'),
    governanceDetailEvidence(changed, 'owner_transfer')
  );
  assert.notEqual(
    governanceDetailEvidence(reviewed, 'yank'),
    governanceDetailEvidence(changed, 'yank')
  );
  assert.equal(
    governanceDetailEvidence({ registryLifecycle: {} }, 'owner_transfer'),
    null
  );
  assert.equal(
    governanceDetailEvidence(
      {
        registryLifecycle: {
          latestRelease: { revision: 7, version: '1.0.0', status: 'published' }
        }
      },
      'yank'
    ),
    null
  );
});

test('private marketplace lifecycle is visible only for an exact confirmed detail scope', () => {
  const scope = { tenantId: 'tenant', expectedSessionId: 'session' };
  const other = { ...scope };
  const detail = {
    slug: 'sample',
    name: 'Sample',
    registryLifecycle: {
      latestRequest: { id: 'private' },
      governanceActions: []
    }
  };
  assert.equal(marketplaceDetailForScope(detail, scope, scope, true), detail);
  for (const [observed, confirmed] of [
    [other, true],
    [scope, false],
    [null, true]
  ]) {
    const redacted = marketplaceDetailForScope(
      detail,
      observed,
      scope,
      confirmed
    );
    assert.equal(redacted.slug, 'sample');
    assert.equal(redacted.name, 'Sample');
    assert.equal(redacted.registryLifecycle, undefined);
  }
  assert.equal(detail.registryLifecycle.latestRequest.id, 'private');
});
