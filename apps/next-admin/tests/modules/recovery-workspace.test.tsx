import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test, { before } from 'node:test';
import { JSDOM } from 'jsdom';
import React, { act } from 'react';
import {
  createWorkspaceCommandGate,
  type BeginWorkspaceWrite,
  type PendingRecoveryCommand
} from '../../src/features/modules/components/workspace-command';

const dom = new JSDOM('<!doctype html><html><body></body></html>', {
  url: 'http://localhost/'
});
Object.assign(globalThis, {
  React,
  window: dom.window,
  document: dom.window.document,
  HTMLElement: dom.window.HTMLElement,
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
let requests: string[] = [];
let fetchHandler: typeof fetch = async (_input, init) => {
  const body = JSON.parse(String(init?.body));
  requests.push(body.query);
  if (!body.query.includes('FailedModuleOperationRecoveryPlans')) {
    throw new Error(
      'disabled recovery controls must not issue a mutation or revision query'
    );
  }
  return new Response(
    JSON.stringify({
      data: {
        failedModuleOperationRecoveryPlans: [
          {
            operationId: 'operation',
            tenantId: 'tenant',
            moduleSlug: 'forum',
            requestedEnabled: true,
            previousEffectiveEnabled: false,
            status: 'committed_hook_failed',
            issue: 'post_hook_failed',
            retryable: false,
            recommendedAction: 'none',
            correlationId: null,
            requestedBy: null,
            errorMessage: 'timeout'
          }
        ]
      }
    }),
    { status: 200, headers: { 'content-type': 'application/json' } }
  );
};
// Apollo caches its HttpLink by URL, so keep one fetch function and swap its handler.
globalThis.fetch = (...args) => fetchHandler(...args);
let createRoot: typeof import('react-dom/client').createRoot;
let FluentProvider: typeof import('@rustok/next-fluent/client').FluentProvider;
let RecoveryWorkspace: typeof import('../../src/features/modules/components/recovery-workspace').RecoveryWorkspace;
before(async () => {
  ({ createRoot } = await import('react-dom/client'));
  ({ FluentProvider } = require('@rustok/next-fluent/client'));
  ({ RecoveryWorkspace } =
    await import('../../src/features/modules/components/recovery-workspace'));
});
const messages = readFileSync('messages/en.ftl', 'utf8');
const opts = { tenantSlug: 'tenant' };

function coordinator() {
  const scope = {};
  const gate = createWorkspaceCommandGate<object>();
  const pendingCommands = new Map<string, PendingRecoveryCommand>();
  const acknowledged: Array<[string, number]> = [];
  let finishCount = 0;
  const beginWrite: BeginWorkspaceWrite = () => {
    const lease = gate.acquire(scope, scope);
    if (!lease) return null;
    return {
      keyFor: () => crypto.randomUUID(),
      confirmKey: () => {},
      acknowledge: (slug, revision) => acknowledged.push([slug, revision]),
      async finish() {
        finishCount++;
        gate.release(lease);
      }
    };
  };
  return {
    scope,
    gate,
    beginWrite,
    pendingCommands,
    acknowledged,
    get finishCount() {
      return finishCount;
    }
  };
}

const permittedPlan = {
  operationId: 'operation',
  tenantId: 'tenant',
  moduleSlug: 'forum',
  requestedEnabled: true,
  previousEffectiveEnabled: false,
  status: 'committed_hook_failed',
  issue: 'post_hook_failed',
  retryable: true,
  recommendedAction: 'retry_post_hook',
  correlationId: null,
  requestedBy: null,
  errorMessage: 'timeout'
};

function response(data: unknown) {
  return new Response(JSON.stringify({ data }), {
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

function recoveryContent(shared: ReturnType<typeof coordinator>, key = 1) {
  return (
    <FluentProvider locale='en' messages={messages}>
      <RecoveryWorkspace
        key={key}
        apiOpts={opts}
        beginWrite={shared.beginWrite}
        pendingCommands={shared.pendingCommands}
      />
    </FluentProvider>
  );
}

test('owner-denied recovery disables retry and compensation and explains uncertainty', async () => {
  requests = [];
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  try {
    await act(async () => {
      root.render(recoveryContent(coordinator()));
    });
    const controls = [...mount.querySelectorAll('button')];
    const retry = controls.find((item) => item.textContent?.trim() === 'Retry');
    const compensation = controls.find(
      (item) => item.textContent?.trim() === 'Compensate'
    );
    assert.ok(retry && compensation, mount.textContent);
    assert.equal(retry.disabled, true);
    assert.equal(compensation.disabled, true);
    assert.match(mount.textContent!, /Automatic recovery is unavailable/);
    await act(async () => {
      retry.click();
      compensation.click();
    });
    assert.equal(
      requests.length,
      1,
      'no recovery or revision requests after clicks'
    );
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('failed recovery reads invalidate the rendered row before a new command', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator();
  let reads = 0;
  let release!: (value: Response) => void;
  const pending = new Promise<Response>((resolve) => {
    release = resolve;
  });
  let writes = 0;
  fetchHandler = async (_input, init) => {
    const { query } = JSON.parse(String(init?.body));
    if (query.includes('FailedModuleOperationRecoveryPlans')) {
      reads++;
      return reads === 1
        ? response({ failedModuleOperationRecoveryPlans: [permittedPlan] })
        : pending;
    }
    writes++;
    throw new Error('stale row must not issue any owner command');
  };
  try {
    await act(async () => root.render(recoveryContent(shared)));
    const retry = button(mount, 'Retry');
    assert.equal(retry.disabled, false);
    await act(async () => {
      button(mount, 'Refresh recovery').click();
      retry.click();
    });
    assert.equal(button(mount, 'Retry').disabled, true);
    await act(async () => {
      release(
        new Response(
          JSON.stringify({ errors: [{ message: 'owner read unavailable' }] }),
          { status: 200, headers: { 'content-type': 'application/json' } }
        )
      );
      await pending;
    });
    assert.match(mount.textContent!, /owner read unavailable/);
    assert.doesNotMatch(mount.textContent!, /No lifecycle recovery items/);
    assert.equal(writes, 0);
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('uncertain and mismatched recovery replies reconcile and retain the exact command across tab remount', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator();
  const sent: Array<{ idempotencyKey: string; expectedRevision: number }> = [];
  let reads = 0;
  let revisionReads = 0;
  fetchHandler = async (_input, init) => {
    const { query, variables } = JSON.parse(String(init?.body));
    if (query.includes('FailedModuleOperationRecoveryPlans')) {
      reads++;
      return response({ failedModuleOperationRecoveryPlans: [permittedPlan] });
    }
    if (query.includes('query TenantModules')) {
      revisionReads++;
      return response({
        tenantModules: {
          snapshot: 'sha256:' + 'a'.repeat(64),
          totalCount: 1,
          rows: [
            { moduleSlug: 'forum', enabled: true, settings: '{}', revision: 7 }
          ]
        }
      });
    }
    if (query.includes('mutation RetryFailedModuleOperationPostHook')) {
      sent.push(variables);
      if (sent.length === 1) throw new Error('response lost');
      return response({
        retryFailedModuleOperationPostHook: {
          ...permittedPlan,
          operationId: sent.length === 2 ? 'wrong' : 'operation'
        }
      });
    }
    throw new Error('unexpected query');
  };
  try {
    await act(async () => root.render(recoveryContent(shared, 1)));
    const other = shared.gate.acquire(shared.scope, shared.scope)!;
    await act(async () => button(mount, 'Retry').click());
    assert.equal(sent.length, 0);
    shared.gate.release(other);
    await act(async () => button(mount, 'Retry').click());
    assert.equal(shared.finishCount, 1);
    assert.match(mount.textContent!, /Recovery outcome not confirmed/);
    assert.equal(reads, 2, 'refresh follows unknown outcome');
    assert.equal(shared.pendingCommands.size, 1);
    await act(async () => root.render(recoveryContent(shared, 2)));
    await act(async () => button(mount, 'Retry').click());
    assert.match(mount.textContent!, /Recovery receipt did not match/);
    assert.equal(shared.pendingCommands.size, 1);
    await act(async () => button(mount, 'Retry').click());
    assert.equal(sent.length, 3);
    assert.deepEqual(sent[0], sent[1]);
    assert.deepEqual(sent[0], sent[2]);
    assert.equal(
      revisionReads,
      1,
      'retries keep the original reviewed revision'
    );
    assert.equal(shared.pendingCommands.size, 0);
    assert.equal(shared.finishCount, 3);
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('compensation refuses a wrong module or regressing revision and acknowledges only valid receipt', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator();
  let writes = 0;
  fetchHandler = async (_input, init) => {
    const { query } = JSON.parse(String(init?.body));
    if (query.includes('FailedModuleOperationRecoveryPlans'))
      return response({ failedModuleOperationRecoveryPlans: [permittedPlan] });
    if (query.includes('query TenantModules'))
      return response({
        tenantModules: {
          snapshot: 'sha256:' + 'b'.repeat(64),
          totalCount: 1,
          rows: [
            { moduleSlug: 'forum', enabled: true, settings: '{}', revision: 7 }
          ]
        }
      });
    if (query.includes('mutation CompensateFailedModuleOperation')) {
      writes++;
      return response({
        compensateFailedModuleOperation: {
          moduleSlug: writes === 1 ? 'blog' : 'forum',
          enabled: false,
          settings: '{}',
          revision: writes === 2 ? 6 : 8
        }
      });
    }
    throw new Error('unexpected query');
  };
  try {
    await act(async () => root.render(recoveryContent(shared)));
    await act(async () => button(mount, 'Compensate').click());
    await act(async () => button(mount, 'Compensate').click());
    assert.deepEqual(shared.acknowledged, []);
    assert.equal(shared.pendingCommands.size, 1);
    await act(async () => button(mount, 'Compensate').click());
    assert.deepEqual(shared.acknowledged, [['forum', 8]]);
    assert.equal(shared.pendingCommands.size, 0);
    assert.equal(shared.finishCount, 3);
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('recovery plans from another tenant are never displayed or actionable', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const shared = coordinator();
  fetchHandler = async () =>
    response({ failedModuleOperationRecoveryPlans: [permittedPlan] });
  try {
    await act(async () =>
      root.render(
        <FluentProvider locale='en' messages={messages}>
          <RecoveryWorkspace
            apiOpts={{
              ...opts,
              tenantId: '00000000-0000-4000-8000-000000000001'
            }}
            beginWrite={shared.beginWrite}
            pendingCommands={shared.pendingCommands}
          />
        </FluentProvider>
      )
    );
    assert.match(
      mount.textContent!,
      /Recovery plans did not match the current tenant/
    );
    assert.doesNotMatch(mount.textContent!, /forum/);
    assert.equal(
      [...mount.querySelectorAll('button')].some(
        (item) => item.textContent?.trim() === 'Retry'
      ),
      false
    );
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});
