import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test, { before } from 'node:test';
import { JSDOM } from 'jsdom';
import React, { act } from 'react';
import type {
  ArtifactInstallationInventoryItem,
  GqlOpts
} from '../../src/shared/api/modules';
import {
  activationEligible,
  freezeActivation,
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
  slug: 'external',
  version: '1.0.0',
  manifestDigest: 'sha256:' + 'a'.repeat(64),
  payloadDigest: 'sha256:' + 'b'.repeat(64),
  status: 'admitted',
  permissionRegistration: 'registered',
  revision: '1'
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
