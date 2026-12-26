import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test, { before } from 'node:test';
import { JSDOM } from 'jsdom';
import React, { act } from 'react';
import type {
  ArtifactInstallationInventoryItem,
  GqlOpts,
  ModuleTransitionCheckpoint
} from '../../src/shared/api/modules';
import {
  activationEligible,
  freezeActivation,
  freezeInventoryCommand,
  inventoryActions,
  validInventoryReceipt,
  validArtifactInventory,
  validGovernedReceipt
} from '../../src/features/modules/components/artifact-inventory-model';

const dom = new JSDOM('<!doctype html><html><body></body></html>', {
  url: 'http://localhost/'
});
Object.assign(globalThis, {
  React,
  window: dom.window,
  document: dom.window.document,
  HTMLElement: dom.window.HTMLElement,
  HTMLInputElement: dom.window.HTMLInputElement,
  Element: dom.window.Element,
  Event: dom.window.Event,
  CustomEvent: dom.window.CustomEvent,
  Node: dom.window.Node,
  NodeFilter: dom.window.NodeFilter,
  MutationObserver: dom.window.MutationObserver,
  getComputedStyle: dom.window.getComputedStyle,
  IS_REACT_ACT_ENVIRONMENT: true
});
Object.defineProperty(globalThis, 'navigator', {
  value: dom.window.navigator,
  configurable: true
});
let fetchHandler: typeof fetch;
globalThis.fetch = (...args) => fetchHandler(...args);
let createRoot: typeof import('react-dom/client').createRoot;
let FluentProvider: typeof import('@rustok/next-fluent/client').FluentProvider;
let Panel: typeof import('../../src/features/modules/components/artifact-inventory-panel').ArtifactInventoryPanel;
before(async () => {
  ({ createRoot } = await import('react-dom/client'));
  ({ FluentProvider } = require('@rustok/next-fluent/client'));
  ({ ArtifactInventoryPanel: Panel } =
    await import('../../src/features/modules/components/artifact-inventory-panel'));
});
const messages = readFileSync('messages/en.ftl', 'utf8');
const opts: GqlOpts = {
  tenantSlug: 'tenant',
  tenantId: '11111111-1111-4111-8111-111111111111',
  expectedSessionId: '22222222-2222-4222-8222-222222222222'
};
const row: ArtifactInstallationInventoryItem = {
  installationId: '33333333-3333-4333-8333-333333333333',
  scopeKind: 'tenant',
  slug: 'external',
  version: '1.0.0',
  manifestDigest: 'sha256:' + 'a'.repeat(64),
  payloadDigest: 'sha256:' + 'b'.repeat(64),
  status: 'admitted',
  permissionRegistration: 'registered',
  revision: '1',
  tenantIntent: { enabled: true, revision: '0', expectedRevision: '1' },
  capabilityGrantRevision: '1',
  previousInstallationId: null,
  rollbackProhibited: false
};
const receipt = {
  operationId: '44444444-4444-4444-8444-444444444444',
  checkpointRevision: 2,
  installationId: row.installationId,
  installationRevision: 2,
  predecessorInstallationId: null,
  predecessorRevision: null,
  readinessReceiptIds: ['55555555-5555-4555-8555-555555555555'],
  resumed: false
};
function content(scope = opts, epoch = 0) {
  return (
    <FluentProvider locale='en' messages={messages}>
      <Panel
        apiOpts={scope}
        writeBlocked={false}
        beginWrite={() => async () => {}}
        refreshEpoch={epoch}
      />
    </FluentProvider>
  );
}
function button(mount: HTMLElement, label: string) {
  const found = [...mount.querySelectorAll('button')].find(
    (x) => x.textContent?.trim() === label
  );
  assert.ok(found, 'missing ' + label);
  return found;
}
function response(data: unknown) {
  return Response.json({ data });
}
async function enterReason(mount: HTMLElement, value: string) {
  const input = mount.querySelector<HTMLInputElement>(
    '#artifact-activation-reason'
  )!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      dom.window.HTMLInputElement.prototype,
      'value'
    )!.set!.call(input, value);
    input.dispatchEvent(new dom.window.Event('input', { bubbles: true }));
  });
}

test('inventory rejects duplicate, pending registration, invalid digests and unsafe revision conversion', () => {
  assert.equal(validArtifactInventory([row]), true);
  assert.equal(validArtifactInventory([row, row]), false);
  assert.equal(
    validArtifactInventory([{ ...row, manifestDigest: 'bad' }]),
    false
  );
  assert.equal(
    activationEligible({ ...row, permissionRegistration: 'pending' }),
    false
  );
  assert.equal(
    activationEligible({ ...row, revision: '9007199254740991' }),
    false
  );
  const command = freezeActivation(row, 'review', '300', crypto.randomUUID())!;
  assert.equal(validGovernedReceipt(command, receipt), true);
  assert.equal(
    validGovernedReceipt(command, { ...receipt, installationRevision: 3 }),
    false
  );
  assert.equal(
    validGovernedReceipt(command, { ...receipt, readinessReceiptIds: [] }),
    false
  );
  assert.equal(freezeActivation(row, '', '300', crypto.randomUUID()), null);
  assert.equal(
    freezeActivation(row, 'review', '604801', crypto.randomUUID()),
    null
  );
});

test('mounted inventory holds a frozen governed command through uncertain receipt, reconciles and never claims observed rollout', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const commands: unknown[] = [];
  fetchHandler = async (_request, init) => {
    const body = JSON.parse(String(init?.body));
    if (body.query.includes('TenantArtifactInstallations'))
      return response({ tenantArtifactInstallations: [row] });
    assert.match(body.query, /startGovernedTenantArtifactTransition/);
    commands.push(body.variables);
    if (commands.length === 1) throw new Error('response lost');
    return response({
      startGovernedTenantArtifactTransition: {
        ...receipt,
        resumed: true,
        readinessReceiptIds: []
      }
    });
  };
  try {
    await act(async () => root.render(content()));
    assert.match(mount.textContent!, /external/);
    await act(async () => button(mount, 'Review governed activation').click());
    assert.equal(button(mount, 'Start governed activation').disabled, true);
    await enterReason(mount, 'reviewed current deployment');
    assert.equal(button(mount, 'Start governed activation').disabled, false);
    await act(async () => button(mount, 'Start governed activation').click());
    assert.match(mount.textContent!, /Outcome not confirmed/);
    await act(async () => button(mount, 'Retry exact confirmation').click());
    assert.deepEqual(commands[0], commands[1]);
    assert.match(mount.textContent!, /Transition receipt confirmed/);
    assert.match(
      mount.textContent!,
      /does not prove that the module is serving/
    );
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('refresh invalidates unsubmitted review and changed scope discards inventory', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  let current = row;
  let dispatches = 0;
  fetchHandler = async (_request, init) => {
    const body = JSON.parse(String(init?.body));
    if (body.query.includes('TenantArtifactInstallations'))
      return response({ tenantArtifactInstallations: [current] });
    dispatches++;
    return response({ startGovernedTenantArtifactTransition: receipt });
  };
  try {
    await act(async () => root.render(content()));
    await act(async () => button(mount, 'Review governed activation').click());
    await enterReason(mount, 'review');
    current = { ...row, revision: '2', status: 'active' };
    await act(async () => button(mount, 'Refresh artifact inventory').click());
    assert.equal(button(mount, 'Start governed activation').disabled, true);
    assert.match(mount.textContent!, /owner inventory has changed/);
    assert.equal(dispatches, 0);
    current = { ...row, slug: 'different_tenant' };
    await act(async () =>
      root.render(
        content({
          ...opts,
          expectedSessionId: '66666666-6666-4666-8666-666666666666'
        })
      )
    );
    assert.match(mount.textContent!, /different_tenant/);
    assert.equal(
      [...mount.querySelectorAll('button')].some(
        (x) => x.textContent?.trim() === 'Start governed activation'
      ),
      false
    );
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('inventory distinguishes tenant-intent CAS from installation revision and protects retained rollback predecessor', () => {
  const predecessor = {
    ...row,
    installationId: '66666666-6666-4666-8666-666666666666',
    status: 'inactive',
    revision: '4',
    capabilityGrantRevision: '7'
  };
  const active = {
    ...row,
    status: 'active',
    revision: '9',
    previousInstallationId: predecessor.installationId,
    tenantIntent: { enabled: true, revision: '2', expectedRevision: '2' }
  };
  const rows = [active, predecessor];
  assert.equal(validArtifactInventory(rows), true);
  assert.deepEqual(inventoryActions(active, rows), [
    'disable',
    'deactivate',
    'rollback'
  ]);
  assert.equal(
    inventoryActions(predecessor, rows).includes('uninstall'),
    false
  );
  const intent = freezeInventoryCommand(
    active,
    rows,
    'disable',
    'withdraw intent',
    '300',
    crypto.randomUUID()
  )!;
  assert.equal(intent.expectedRevision, 2);
  assert.equal(
    validInventoryReceipt(intent, {
      action: 'disable',
      receipt: {
        installationId: active.installationId,
        enabled: false,
        revision: 3,
        expectedRevision: 3
      }
    }),
    true
  );
  assert.equal(
    validInventoryReceipt(intent, {
      action: 'disable',
      receipt: {
        installationId: active.installationId,
        enabled: false,
        revision: 9,
        expectedRevision: 9
      }
    }),
    false
  );
  const rollback = freezeInventoryCommand(
    active,
    rows,
    'rollback',
    'restore predecessor',
    '300',
    crypto.randomUUID()
  )!;
  assert.ok(rollback.action === 'rollback');
  assert.equal(rollback.targetCapabilityGrantRevision, 7);
  assert.equal(rollback.targetInstallationId, predecessor.installationId);
  assert.equal(
    validInventoryReceipt(rollback, {
      action: 'rollback',
      receipt: {
        operationId: receipt.operationId,
        sourceInstallationId: active.installationId,
        targetInstallationId: predecessor.installationId,
        sourceRevision: 10,
        targetRevision: 5
      }
    }),
    true
  );
  assert.equal(
    validInventoryReceipt(rollback, {
      action: 'rollback',
      receipt: {
        operationId: receipt.operationId,
        sourceInstallationId: active.installationId,
        targetInstallationId: active.installationId,
        sourceRevision: 10,
        targetRevision: 5
      }
    }),
    false
  );
  assert.equal(
    inventoryActions({ ...active, rollbackProhibited: true }, rows).includes(
      'rollback'
    ),
    false
  );
  assert.equal(
    validArtifactInventory([
      {
        ...row,
        tenantIntent: { enabled: true, revision: '2', expectedRevision: '1' }
      }
    ]),
    false
  );
  const platform: ArtifactInstallationInventoryItem = {
    ...active,
    scopeKind: 'platform',
    previousInstallationId: null,
    rollbackProhibited: true
  };
  assert.equal(validArtifactInventory([platform]), true);
  assert.deepEqual(inventoryActions(platform, [platform]), ['disable']);
});

test('mounted inventory sends exact disable intent CAS and retries the same frozen key without claiming runtime availability', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const active = {
    ...row,
    status: 'active',
    revision: '8',
    tenantIntent: { enabled: true, revision: '0', expectedRevision: '1' }
  };
  const commands: unknown[] = [];
  fetchHandler = async (_request, init) => {
    const body = JSON.parse(String(init?.body));
    if (body.query.includes('TenantArtifactInstallations'))
      return response({ tenantArtifactInstallations: [active] });
    assert.match(body.query, /setArtifactTenantEnabled/);
    commands.push(body.variables);
    assert.equal(body.variables.expectedRevision, 1);
    assert.equal(body.variables.enabled, false);
    if (commands.length === 1) throw new Error('response lost');
    return response({
      setArtifactTenantEnabled: {
        installationId: active.installationId,
        enabled: false,
        revision: 2,
        expectedRevision: 2
      }
    });
  };
  await act(async () => {
    root.render(content());
  });
  await act(async () => {
    button(mount, 'Review disable tenant intent').click();
  });
  await enterReason(mount, 'withdraw tenant intent');
  await act(async () => {
    button(mount, 'Confirm reviewed operation').click();
  });
  await act(async () => {
    button(mount, 'Retry exact confirmation').click();
  });
  assert.equal(commands.length, 2);
  assert.deepEqual(commands[0], commands[1]);
  assert.match(mount.textContent ?? '', /Owner operation receipt confirmed/);
  assert.match(mount.textContent ?? '', /does not prove/);
  await act(async () => {
    root.unmount();
  });
  mount.remove();
});

test('mounted inventory dispatches exact enable, deactivate, uninstall and predecessor rollback inputs', async () => {
  const predecessor: ArtifactInstallationInventoryItem = {
    ...row,
    installationId: '77777777-7777-4777-8777-777777777777',
    version: '0.9.0',
    status: 'inactive',
    revision: '4',
    capabilityGrantRevision: '7'
  };
  const active: ArtifactInstallationInventoryItem = {
    ...row,
    status: 'active',
    revision: '8',
    previousInstallationId: predecessor.installationId
  };
  const cases = [
    {
      label: 'Review enable tenant intent',
      rows: [
        {
          ...active,
          tenantIntent: { enabled: false, revision: '3', expectedRevision: '3' }
        }
      ],
      field: 'setArtifactTenantEnabled',
      expected: 3,
      receipt: {
        installationId: active.installationId,
        enabled: true,
        revision: 4,
        expectedRevision: 4
      }
    },
    {
      label: 'Review deactivation',
      rows: [active, predecessor],
      field: 'deactivateTenantArtifact',
      expected: 8,
      receipt: {
        installationId: active.installationId,
        operationId: receipt.operationId,
        revision: 9
      }
    },
    {
      label: 'Review inactive uninstall',
      rows: [predecessor],
      field: 'uninstallTenantArtifact',
      expected: 4,
      receipt: {
        installationId: predecessor.installationId,
        operationId: receipt.operationId,
        revision: 5
      }
    },
    {
      label: 'Review direct predecessor rollback',
      rows: [active, predecessor],
      field: 'rollbackTenantArtifact',
      expected: 8,
      receipt: {
        sourceInstallationId: active.installationId,
        targetInstallationId: predecessor.installationId,
        operationId: receipt.operationId,
        sourceRevision: 9,
        targetRevision: 5
      }
    }
  ];
  for (const scenario of cases) {
    const mount = document.createElement('div');
    document.body.append(mount);
    const root = createRoot(mount);
    let sent = 0;
    fetchHandler = async (_request, init) => {
      const body = JSON.parse(String(init?.body));
      if (body.query.includes('TenantArtifactInstallations'))
        return response({ tenantArtifactInstallations: scenario.rows });
      assert.ok(body.query.includes(scenario.field));
      assert.equal(body.variables.expectedRevision, scenario.expected);
      assert.equal(
        body.variables.installationId,
        scenario.rows[0].installationId
      );
      assert.equal(body.variables.reason, 'review operation');
      if (scenario.field === 'rollbackTenantArtifact')
        assert.equal(body.variables.targetCapabilityGrantRevision, 7);
      if (scenario.field === 'setArtifactTenantEnabled')
        assert.equal(body.variables.enabled, true);
      assert.match(body.variables.idempotencyKey, /^[0-9a-f-]{36}$/);
      sent++;
      return response({ [scenario.field]: scenario.receipt });
    };
    await act(async () => {
      root.render(content());
    });
    await act(async () => {
      button(mount, scenario.label).click();
    });
    if (scenario.field === 'rollbackTenantArtifact')
      assert.match(
        mount.textContent ?? '',
        new RegExp(predecessor.installationId)
      );
    await enterReason(mount, 'review operation');
    await act(async () => {
      button(mount, 'Confirm reviewed operation').click();
    });
    assert.equal(sent, 1);
    assert.match(mount.textContent ?? '', /Owner operation receipt confirmed/);
    await act(async () => {
      root.unmount();
    });
    mount.remove();
  }
});

test('transition finalization needs deliberate confirmation and rejects stale review after checkpoint revision changes', async () => {
  const { TransitionControlCard } =
    await import('../../src/features/modules/components/transition-control-card');
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const commandRevisions: number[] = [];
  const checkpoint: ModuleTransitionCheckpoint = {
    operationId: receipt.operationId,
    revision: 3,
    moduleSlug: row.slug,
    predecessorDigest: row.manifestDigest,
    candidateDigest: row.payloadDigest,
    state: 'OBSERVING',
    securityEpoch: 1,
    recoveryAttemptCount: 0,
    createdAt: '2026-12-25T10:00:00Z',
    updatedAt: '2026-12-25T10:00:00Z'
  };
  const render = (revision: number) => (
    <FluentProvider locale='en' messages={messages}>
      <TransitionControlCard
        checkpoint={{ ...checkpoint, revision }}
        busy={false}
        onAction={(value, action) => {
          if (action.kind === 'finalize') commandRevisions.push(value.revision);
        }}
      />
    </FluentProvider>
  );
  await act(async () => {
    root.render(render(3));
  });
  await act(async () => {
    button(mount, 'Review finalization').click();
  });
  assert.equal(commandRevisions.length, 0);
  assert.match(
    mount.textContent ?? '',
    /independently verifying the actual candidate runtime/
  );
  await act(async () => {
    root.render(render(4));
  });
  assert.equal(
    [...mount.querySelectorAll('button')].some(
      (value) => value.textContent?.trim() === 'Confirm verified convergence'
    ),
    false
  );
  await act(async () => {
    button(mount, 'Review finalization').click();
  });
  await act(async () => {
    button(mount, 'Confirm verified convergence').click();
  });
  assert.deepEqual(commandRevisions, [4]);
  await act(async () => {
    root.unmount();
  });
  mount.remove();
});
