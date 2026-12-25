import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test, { before } from 'node:test';
import { JSDOM } from 'jsdom';
import React, { act } from 'react';
import type {
  ArtifactAdmissionPreview,
  GqlOpts,
  MarketplaceModule
} from '../../src/shared/api/modules';
import {
  artifactAdmissionChoices,
  reviewedAdmission,
  validAdmissionReceipt
} from '../../src/features/modules/components/artifact-admission-model';

const dom = new JSDOM('<!doctype html><html><body></body></html>', {
  url: 'http://localhost/'
});
Object.assign(globalThis, {
  React,
  window: dom.window,
  document: dom.window.document,
  HTMLElement: dom.window.HTMLElement,
  HTMLSelectElement: dom.window.HTMLSelectElement,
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
let Panel: typeof import('../../src/features/modules/components/artifact-admission-panel').ArtifactAdmissionPanel;
before(async () => {
  ({ createRoot } = await import('react-dom/client'));
  ({ FluentProvider } = require('@rustok/next-fluent/client'));
  ({ ArtifactAdmissionPanel: Panel } =
    await import('../../src/features/modules/components/artifact-admission-panel'));
});
const messages = readFileSync('messages/en.ftl', 'utf8');
const opts: GqlOpts = {
  tenantSlug: 'tenant',
  tenantId: '11111111-1111-4111-8111-111111111111',
  expectedSessionId: '22222222-2222-4222-8222-222222222222'
};
const modules: MarketplaceModule[] = [
  {
    slug: 'external',
    name: 'External',
    latestVersion: '2.0.0',
    description: 'External',
    source: 'registry',
    kind: 'optional',
    category: 'tool',
    crateName: 'external',
    dependencies: [],
    ownership: 'third_party',
    trustLevel: 'unverified',
    signaturePresent: true,
    versions: [
      { version: '1.0.0', yanked: false, signaturePresent: true },
      { version: '2.0.0', yanked: true, signaturePresent: true }
    ],
    compatible: true,
    recommendedAdminSurfaces: [],
    showcaseAdminSurfaces: [],
    installed: false,
    updateAvailable: false
  }
];
const preview: ArtifactAdmissionPreview = {
  slug: 'external',
  version: '1.0.0',
  manifestDigest: 'sha256:' + 'a'.repeat(64),
  payloadDigest: 'sha256:' + 'b'.repeat(64),
  confirmationDigest: 'sha256:' + 'c'.repeat(64),
  dependencies: [
    {
      slug: 'dependency',
      version: '1.0.0',
      manifestDigest: 'sha256:' + 'd'.repeat(64),
      payloadDigest: 'sha256:' + 'e'.repeat(64)
    }
  ],
  grantedCapabilities: ['platform.events'],
  trustPolicyRevision: '1',
  capabilityPolicyRevision: '2',
  capabilityGrantRevision: '3'
};
const receipt = {
  installationId: '33333333-3333-4333-8333-333333333333',
  created: false,
  permissionRegistration: 'pending' as const
};
function content(scope = opts) {
  return (
    <FluentProvider locale='en' messages={messages}>
      <Panel
        catalog={modules}
        apiOpts={scope}
        writeBlocked={false}
        beginWrite={() => async () => {}}
      />
    </FluentProvider>
  );
}
function button(mount: HTMLElement, label: string) {
  const result = [...mount.querySelectorAll('button')].find(
    (item) => item.textContent?.trim() === label
  );
  assert.ok(result, 'missing ' + label);
  return result;
}
async function select(mount: HTMLElement) {
  const control = mount.querySelector('select')!;
  assert.equal(control.options.length, 2);
  await act(async () => {
    control.value = control.options[1].value;
    control.dispatchEvent(new dom.window.Event('change', { bubbles: true }));
  });
}

test('selection and response validation reject yanked/native/core releases and mismatched or invalid reviews', () => {
  assert.deepEqual(
    artifactAdmissionChoices([
      ...modules,
      { ...modules[0], slug: 'native', source: 'path' },
      { ...modules[0], slug: 'core', kind: 'core' }
    ]),
    [{ slug: 'external', version: '1.0.0' }]
  );
  const key = crypto.randomUUID();
  const selection = { slug: 'external', version: '1.0.0' };
  assert.equal(
    reviewedAdmission(selection, { ...preview, version: '2.0.0' }, key),
    null
  );
  assert.equal(
    reviewedAdmission(
      selection,
      { ...preview, confirmationDigest: 'bad' },
      key
    ),
    null
  );
  assert.equal(
    reviewedAdmission(
      selection,
      { ...preview, trustPolicyRevision: '9223372036854775808' },
      key
    ),
    null
  );
  assert.equal(
    reviewedAdmission(
      selection,
      { ...preview, confirmationDigest: preview.confirmationDigest + '\n' },
      key
    ),
    null
  );
  assert.equal(
    reviewedAdmission(
      selection,
      { ...preview, trustPolicyRevision: '1\n' },
      key
    ),
    null
  );
  assert.equal(reviewedAdmission(selection, preview, key)?.idempotencyKey, key);
  assert.equal(validAdmissionReceipt(receipt), true);
  assert.equal(
    validAdmissionReceipt({
      ...receipt,
      installationId: '00000000-0000-0000-0000-000000000000'
    }),
    false
  );
});

test('mounted operator review freezes exact confirmation after transport loss and retries pending permission registration', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  const requests: Array<{ url: string; body: string }> = [];
  let attempts = 0;
  fetchHandler = async (input, init) => {
    const url = String(input);
    requests.push({ url, body: String(init?.body) });
    assert.equal(
      (init?.headers as Record<string, string>)['X-Tenant-ID'],
      opts.tenantId
    );
    if (url.endsWith('/preview')) return Response.json(preview);
    attempts++;
    if (attempts === 1) throw new Error('response lost');
    return Response.json({
      ...receipt,
      permissionRegistration: attempts === 2 ? 'pending' : 'registered'
    });
  };
  try {
    await act(async () => {
      root.render(content());
    });
    assert.equal(button(mount, 'Review admission').disabled, true);
    await select(mount);
    await act(async () => {
      button(mount, 'Review admission').click();
    });
    assert.match(mount.textContent!, /platform.events/);
    assert.match(mount.textContent!, /dependency/);
    assert.match(mount.textContent!, /sha256:/);
    await act(async () => {
      button(mount, 'Confirm tenant admission').click();
    });
    assert.match(mount.textContent!, /Outcome not confirmed/);
    await act(async () => {
      button(mount, 'Retry exact confirmation').click();
    });
    assert.match(mount.textContent!, /Permission registration is pending/);
    await act(async () => {
      button(mount, 'Retry exact confirmation').click();
    });
    assert.match(mount.textContent!, /Existing admission receipt recovered/);
    assert.deepEqual(JSON.parse(requests[0].body), {
      slug: 'external',
      version: '1.0.0'
    });
    assert.equal(requests[1].body, requests[2].body);
    assert.equal(requests[2].body, requests[3].body);
    assert.deepEqual(Object.keys(JSON.parse(requests[1].body)).sort(), [
      'confirmationDigest',
      'idempotencyKey',
      'slug',
      'version'
    ]);
    assert.equal(
      JSON.parse(requests[1].body).confirmationDigest,
      preview.confirmationDigest
    );
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});

test('late preview from replaced session cannot be confirmed or displayed', async () => {
  const mount = document.createElement('div');
  document.body.append(mount);
  const root = createRoot(mount);
  let release!: (value: Response) => void;
  fetchHandler = () =>
    new Promise<Response>((resolve) => {
      release = resolve;
    });
  try {
    await act(async () => root.render(content()));
    await select(mount);
    await act(async () => button(mount, 'Review admission').click());
    await act(async () =>
      root.render(
        content({
          ...opts,
          expectedSessionId: '44444444-4444-4444-8444-444444444444'
        })
      )
    );
    await act(async () => release(Response.json(preview)));
    assert.equal(
      mount.textContent!.includes(preview.confirmationDigest),
      false
    );
    assert.equal(button(mount, 'Review admission').disabled, true);
    assert.equal(
      [...mount.querySelectorAll('button')].some(
        (item) => item.textContent?.trim() === 'Confirm tenant admission'
      ),
      false
    );
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});
