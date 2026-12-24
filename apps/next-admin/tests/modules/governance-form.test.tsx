import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test, { before } from 'node:test';
import { JSDOM } from 'jsdom';
import React, { act } from 'react';
import {
  createWorkspaceCommandGate,
  type BeginWorkspaceWrite
} from '../../src/features/modules/components/workspace-command';
import type {
  GqlOpts,
  MarketplaceModule,
  RegistryGovernanceAction
} from '../../src/shared/api/modules';

const dom = new JSDOM('<!doctype html><html><body></body></html>', {
  url: 'http://localhost/'
});
Object.assign(globalThis, {
  React,
  window: dom.window,
  document: dom.window.document,
  HTMLElement: dom.window.HTMLElement,
  HTMLInputElement: dom.window.HTMLInputElement,
  HTMLTextAreaElement: dom.window.HTMLTextAreaElement,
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
let GovernanceForm: typeof import('../../src/features/modules/components/detail/governance-form').GovernanceForm;
before(async () => {
  ({ createRoot } = await import('react-dom/client'));
  ({ FluentProvider } = require('@rustok/next-fluent/client'));
  ({ GovernanceForm } =
    await import('../../src/features/modules/components/detail/governance-form'));
});
const messages = readFileSync('messages/en.ftl', 'utf8');
const opts: GqlOpts = {
  tenantSlug: 'tenant',
  tenantId: '11111111-1111-4111-8111-111111111111',
  expectedSessionId: '22222222-2222-4222-8222-222222222222'
};
const requestId = 'rpr_' + 'a'.repeat(64);
const validatePolicy: RegistryGovernanceAction = {
  key: 'validate',
  reasonRequired: false,
  reasonCodeRequired: false,
  reasonCodes: [],
  destructive: false
};
const rejectPolicy: RegistryGovernanceAction = {
  key: 'reject',
  reasonRequired: true,
  reasonCodeRequired: true,
  reasonCodes: ['security'],
  destructive: true
};
const yankPolicy: RegistryGovernanceAction = {
  key: 'yank',
  reasonRequired: false,
  reasonCodeRequired: false,
  reasonCodes: [],
  destructive: true
};

function ownerModule(release = '1.0.0'): MarketplaceModule {
  return {
    slug: 'forum',
    name: 'Forum',
    latestVersion: '2.0.0',
    description: 'Forum',
    source: 'registry',
    kind: 'optional',
    category: 'community',
    crateName: 'rustok-forum',
    dependencies: [],
    ownership: 'community',
    trustLevel: 'sandboxed',
    signaturePresent: false,
    versions: [],
    compatible: true,
    recommendedAdminSurfaces: [],
    showcaseAdminSurfaces: [],
    installed: false,
    updateAvailable: false,
    registryLifecycle: {
      latestRequest: { id: requestId, revision: 7, status: 'validated' },
      latestRelease: {
        revision: 7,
        version: release,
        status: 'published',
        publishedAt: '2026-12-01T00:00:00Z',
        yankedAt: null
      },
      ownerBinding: null,
      governanceActions: [yankPolicy]
    }
  };
}

function status(revision = 7) {
  return {
    request_id: requestId,
    revision,
    attachmentRevision: 1,
    slug: 'forum',
    version: '2.0.0',
    artifactOrigin: 'source',
    status: 'validated',
    accepted: true,
    warnings: [],
    errors: [],
    followUpGates: [],
    validationStages: [],
    approvalOverrideRequired: false,
    approvalPublisherId: null,
    approvalOverrideReasonCodes: [],
    governanceActions: [validatePolicy, rejectPolicy]
  };
}

function receipt(
  action: string,
  dryRun: boolean,
  slug = 'forum',
  expectedRevision = 7
) {
  const decision =
    !dryRun &&
    ['approve', 'reject', 'request_changes', 'hold', 'resume'].includes(action);
  const settledStatus =
    action === 'approve'
      ? 'published'
      : action === 'reject'
        ? 'rejected'
        : action === 'hold'
          ? 'on_hold'
          : action === 'request_changes'
            ? 'changes_requested'
            : 'approved';
  return {
    action,
    dry_run: dryRun,
    accepted: true,
    request_id: requestId,
    status: dryRun ? 'dry_run' : decision ? settledStatus : 'validated',
    ...(decision ? { resultingRequestRevision: expectedRevision + 1 } : {}),
    slug,
    version: '2.0.0',
    warnings: [],
    errors: []
  };
}

function json(data: unknown) {
  return new Response(JSON.stringify(data), {
    status: 200,
    headers: { 'content-type': 'application/json' }
  });
}

function button(mount: HTMLElement, label: string) {
  const found = [...mount.querySelectorAll('button')].find(
    (item) => item.textContent?.trim() === label
  );
  assert.ok(found, `missing ${label}`);
  return found;
}

function setInput(
  input: HTMLInputElement | HTMLTextAreaElement,
  value: string
) {
  const prototype =
    input.tagName === 'TEXTAREA'
      ? dom.window.HTMLTextAreaElement.prototype
      : dom.window.HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(prototype, 'value')!.set!.call(input, value);
  input.dispatchEvent(new dom.window.Event('input', { bubbles: true }));
}

function coordinator() {
  const scope = {};
  const gate = createWorkspaceCommandGate<object>();
  const keys = new Map<string, string>();
  let finishes = 0;
  const beginWrite: BeginWorkspaceWrite = () => {
    const lease = gate.acquire(scope, scope);
    if (!lease) return null;
    return {
      keyFor(identity) {
        const key = keys.get(identity) ?? crypto.randomUUID();
        keys.set(identity, key);
        return key;
      },
      confirmKey(identity) {
        keys.delete(identity);
      },
      acknowledge() {},
      async finish() {
        finishes++;
        gate.release(lease);
      }
    };
  };
  return {
    gate,
    scope,
    keys,
    beginWrite,
    get finishes() {
      return finishes;
    }
  };
}

function content(
  shared: ReturnType<typeof coordinator>,
  module: MarketplaceModule,
  key = 1,
  apiOpts = opts
) {
  return (
    <FluentProvider locale='en' messages={messages}>
      <GovernanceForm
        key={key}
        module={module}
        apiOpts={apiOpts}
        beginWrite={shared.beginWrite}
        writeBlocked={false}
        onRefresh={() => {}}
      />
    </FluentProvider>
  );
}

test('governance rejects duplicate dispatch, retains exact key across panel remount, and reconciles uncertain receipts', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator(),
    module = ownerModule();
  const keys: string[] = [];
  let reads = 0;
  let release!: (value: Response) => void;
  const pending = new Promise<Response>((resolve) => {
    release = resolve;
  });
  fetchHandler = async (_input, init) => {
    if (init?.method === 'GET') {
      reads++;
      return json(status());
    }
    keys.push(new Headers(init?.headers).get('Idempotency-Key')!);
    if (keys.length === 1) return pending;
    if (keys.length === 2) return json(receipt('approve', true));
    return json(receipt('validate', true));
  };
  try {
    await act(async () => root.render(content(shared, module)));
    const validate = button(mount, 'Validate');
    await act(async () => {
      validate.click();
      validate.click();
    });
    assert.equal(keys.length, 1);
    assert.equal(shared.gate.acquire(shared.scope, shared.scope), null);
    await act(async () => {
      release(new Response('bad gateway', { status: 502 }));
      await pending;
    });
    assert.match(mount.textContent!, /Governance outcome not confirmed/);
    assert.equal(shared.finishes, 1);
    assert.equal(shared.keys.size, 1);
    assert.ok(reads >= 3, 'owner status reconciled on response loss');
    await act(async () => root.render(content(shared, module, 2)));
    await act(async () => button(mount, 'Validate').click());
    assert.match(mount.textContent!, /Governance receipt does not match/);
    assert.equal(shared.keys.size, 1);
    await act(async () => button(mount, 'Validate').click());
    assert.deepEqual(keys, [keys[0], keys[0], keys[0]]);
    assert.equal(shared.keys.size, 0);
    assert.equal(shared.finishes, 3);
    assert.match(mount.textContent!, /Action: validate/);
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('worker-failure retry sends the reviewed rejected revision and explicit retry intent', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator();
  let writes = 0;
  fetchHandler = async (_input, init) => {
    if (init?.method === 'GET')
      return json({
        ...status(9),
        status: 'rejected',
        accepted: false,
        governanceActions: [validatePolicy]
      });
    writes++;
    const command = JSON.parse(String(init?.body));
    assert.equal(command.expectedRequestRevision, 9);
    assert.equal(command.retryRejected, true);
    assert.equal(command.dry_run, false);
    assert.ok(new Headers(init?.headers).get('Idempotency-Key'));
    return json(receipt('validate', false));
  };
  try {
    await act(async () => root.render(content(shared, ownerModule())));
    await act(async () =>
      mount.querySelector<HTMLButtonElement>('[role="checkbox"]')!.click()
    );
    await act(async () => button(mount, 'Validate').click());
    assert.equal(writes, 1);
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('final approval forwards exact reviewed revision and key, without unrelated form data', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator();
  const writes: Array<{ body: Record<string, unknown>; key: string }> = [];
  fetchHandler = async (_input, init) => {
    if (init?.method === 'GET')
      return json({
        ...status(9),
        status: 'approved',
        approvalPublisherId: '33333333-3333-4333-8333-333333333333',
        governanceActions: [{ ...validatePolicy, key: 'approve' }]
      });
    writes.push({
      body: JSON.parse(String(init?.body)),
      key: new Headers(init?.headers).get('Idempotency-Key')!
    });
    return writes.length === 1
      ? new Response('response lost', { status: 502 })
      : json(
          receipt(
            'approve',
            false,
            'forum',
            JSON.parse(String(init?.body)).expectedRequestRevision
          )
        );
  };
  try {
    await act(async () => root.render(content(shared, ownerModule())));
    await act(async () =>
      mount.querySelector<HTMLButtonElement>('[role="checkbox"]')!.click()
    );
    await act(async () =>
      setInput(mount.querySelector('textarea')!, 'unrelated old form reason')
    );
    await act(async () => button(mount, 'Approve').click());
    await act(async () => button(mount, 'Approve').click());
    assert.equal(writes.length, 2);
    assert.deepEqual(writes[0].body, {
      schema_version: 1,
      dry_run: false,
      expectedRequestRevision: 9,
      expectedPublisherId: '33333333-3333-4333-8333-333333333333'
    });
    assert.deepEqual(writes[1], writes[0]);
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('approval refuses a changed publisher even with the same request revision', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator();
  let publisherId = '33333333-3333-4333-8333-333333333333';
  let writes = 0;
  fetchHandler = async (_input, init) => {
    if (init?.method === 'GET')
      return json({
        ...status(9),
        status: 'approved',
        approvalPublisherId: publisherId,
        governanceActions: [{ ...validatePolicy, key: 'approve' }]
      });
    writes++;
    return json(
      receipt(
        'approve',
        false,
        'forum',
        JSON.parse(String(init?.body)).expectedRequestRevision
      )
    );
  };
  try {
    await act(async () => root.render(content(shared, ownerModule())));
    assert.match(mount.textContent!, /33333333-3333-4333-8333-333333333333/);
    await act(async () =>
      mount.querySelector<HTMLButtonElement>('[role="checkbox"]')!.click()
    );
    publisherId = '44444444-4444-4444-8444-444444444444';
    await act(async () => button(mount, 'Approve').click());
    assert.equal(writes, 0);
    assert.match(mount.textContent!, /Registry request changed/);
    assert.match(mount.textContent!, /44444444-4444-4444-8444-444444444444/);
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('approval override submits the reviewed reason and reason code with the revision', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator();
  let writes = 0;
  fetchHandler = async (_input, init) => {
    if (init?.method === 'GET')
      return json({
        ...status(10),
        status: 'approved',
        approvalOverrideRequired: true,
        approvalPublisherId: '33333333-3333-4333-8333-333333333333',
        approvalOverrideReasonCodes: ['manual_review_complete'],
        governanceActions: [
          {
            key: 'approve',
            destructive: false,
            reasonRequired: true,
            reasonCodeRequired: true,
            reasonCodes: ['manual_review_complete']
          }
        ]
      });
    writes++;
    assert.deepEqual(JSON.parse(String(init?.body)), {
      schema_version: 1,
      dry_run: false,
      expectedRequestRevision: 10,
      expectedPublisherId: '33333333-3333-4333-8333-333333333333',
      reason: 'manual review',
      reason_code: 'manual_review_complete'
    });
    return json(
      receipt(
        'approve',
        false,
        'forum',
        JSON.parse(String(init?.body)).expectedRequestRevision
      )
    );
  };
  try {
    await act(async () => root.render(content(shared, ownerModule())));
    await act(async () =>
      mount.querySelector<HTMLButtonElement>('[role="checkbox"]')!.click()
    );
    await act(async () =>
      setInput(
        mount.querySelector<HTMLInputElement>('input[placeholder^="e.g."]')!,
        'manual_review_complete'
      )
    );
    await act(async () =>
      setInput(mount.querySelector('textarea')!, 'manual review')
    );
    await act(async () => button(mount, 'Approve').click());
    assert.equal(writes, 1);
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('destructive confirmation is invalidated when reviewed request revision changes', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator(),
    module = ownerModule();
  let revision = 7;
  let writes = 0;
  fetchHandler = async (_input, init) => {
    if (init?.method === 'GET') return json(status(revision));
    writes++;
    assert.equal(JSON.parse(String(init?.body)).expectedRequestRevision, 8);
    return json(
      receipt(
        'reject',
        false,
        'forum',
        JSON.parse(String(init?.body)).expectedRequestRevision
      )
    );
  };
  try {
    await act(async () => root.render(content(shared, module)));
    const dryRun = mount.querySelector<HTMLButtonElement>('[role="checkbox"]')!;
    await act(async () => dryRun.click());
    await act(async () =>
      setInput(
        mount.querySelector<HTMLInputElement>('input[placeholder^="e.g."]')!,
        'security'
      )
    );
    await act(async () =>
      setInput(mount.querySelector('textarea')!, 'reviewed reason')
    );
    await act(async () => button(mount, 'Reject').click());
    assert.equal(writes, 0);
    revision = 8;
    await act(async () => button(mount, 'Confirm Reject?').click());
    assert.equal(writes, 0);
    assert.match(mount.textContent!, /Registry request changed/);
    assert.match(mount.textContent!, /revision 8/);
    await act(async () => button(mount, 'Reject').click());
    await act(async () => button(mount, 'Confirm Reject?').click());
    assert.equal(writes, 1);
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('review retry retains its original revision and UUID, while a new reviewed revision gets a new UUID', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator();
  let revision = 7;
  const writes: Array<{ revision: number; key: string }> = [];
  fetchHandler = async (_input, init) => {
    if (init?.method === 'GET') return json(status(revision));
    writes.push({
      revision: JSON.parse(String(init?.body)).expectedRequestRevision,
      key: new Headers(init?.headers).get('Idempotency-Key')!
    });
    if (writes.length === 2) revision = 8;
    return new Response('response lost', { status: 502 });
  };
  try {
    await act(async () => root.render(content(shared, ownerModule())));
    await act(async () =>
      mount.querySelector<HTMLButtonElement>('[role="checkbox"]')!.click()
    );
    await act(async () =>
      setInput(
        mount.querySelector<HTMLInputElement>('input[placeholder^="e.g."]')!,
        'security'
      )
    );
    await act(async () =>
      setInput(mount.querySelector('textarea')!, 'reviewed reason')
    );
    for (let i = 0; i < 3; i++) {
      await act(async () => button(mount, 'Reject').click());
      await act(async () => button(mount, 'Confirm Reject?').click());
    }
    assert.deepEqual(
      writes.map((write) => write.revision),
      [7, 7, 8]
    );
    assert.equal(writes[0].key, writes[1].key);
    assert.notEqual(writes[1].key, writes[2].key);
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('changed selected release prevents governance dispatch', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator(),
    module = ownerModule();
  let writes = 0;
  fetchHandler = async (input, init) => {
    if (init?.method === 'GET') return json(status());
    if (String(input).includes('/graphql'))
      return json({ data: { marketplaceModule: ownerModule('1.1.0') } });
    writes++;
    return json(receipt('yank', true));
  };
  try {
    await act(async () => root.render(content(shared, module)));
    await act(async () => button(mount, 'Yank v1.0.0').click());
    assert.equal(writes, 0);
    assert.match(
      mount.textContent!,
      /Registry release or governance policy changed/
    );
    assert.equal(shared.finishes, 1);
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('release review refuses a changed authority revision even if status and timestamps match', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator();
  const module = ownerModule();
  const changed = structuredClone(module);
  changed.registryLifecycle!.latestRelease!.revision = 8;
  let writes = 0;
  fetchHandler = async (input, init) => {
    if (init?.method === 'GET') return json(status());
    if (String(input).includes('/graphql'))
      return json({ data: { marketplaceModule: changed } });
    writes++;
    return json(receipt('yank', true));
  };
  try {
    await act(async () => root.render(content(shared, module)));
    await act(async () => button(mount, 'Yank v1.0.0').click());
    assert.equal(writes, 0);
    assert.match(
      mount.textContent!,
      /Registry release or governance policy changed/
    );
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('late governance reply cannot notify a new session or render its receipt there', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator(),
    module = ownerModule();
  let release!: (value: Response) => void;
  const pending = new Promise<Response>((resolve) => {
    release = resolve;
  });
  fetchHandler = async (_input, init) =>
    init?.method === 'GET' ? json(status()) : pending;
  try {
    await act(async () => root.render(content(shared, module)));
    await act(async () => button(mount, 'Validate').click());
    const next = {
      ...opts,
      expectedSessionId: '33333333-3333-4333-8333-333333333333'
    };
    shared.gate.reset();
    await act(async () => root.render(content(shared, module, 1, next)));
    await act(async () => {
      release(json(receipt('validate', true)));
      await pending;
    });
    assert.doesNotMatch(mount.textContent!, /Action: validate/);
    assert.equal(shared.finishes, 1);
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('changed owner binding requires fresh review before owner transfer', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator();
  const module = ownerModule();
  const ownerPolicy: RegistryGovernanceAction = {
    key: 'owner_transfer',
    reasonRequired: false,
    reasonCodeRequired: false,
    reasonCodes: [],
    destructive: true
  };
  module.registryLifecycle!.ownerBinding = {
    revision: 7,
    owner: 'previous',
    updatedAt: '2026-12-01T00:00:00Z'
  };
  module.registryLifecycle!.governanceActions = [ownerPolicy];
  const changed = structuredClone(module);
  changed.registryLifecycle!.ownerBinding = {
    revision: 8,
    owner: 'replacement',
    updatedAt: '2026-12-02T00:00:00Z'
  };
  let writes = 0;
  fetchHandler = async (input, init) => {
    if (init?.method === 'GET') return json(status());
    if (String(input).includes('/graphql'))
      return json({ data: { marketplaceModule: changed } });
    writes++;
    return json({
      ...receipt('owner_transfer', true),
      request_id: null,
      version: ''
    });
  };
  try {
    await act(async () => root.render(content(shared, module)));
    await act(async () =>
      setInput(
        mount.querySelector<HTMLInputElement>(
          'input[placeholder^="00000000"]'
        )!,
        '55555555-5555-4555-8555-555555555555'
      )
    );
    await act(async () => button(mount, 'Transfer Owner').click());
    assert.equal(writes, 0);
    assert.match(
      mount.textContent!,
      /Registry release or governance policy changed/
    );
    assert.equal(shared.finishes, 1);
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});
