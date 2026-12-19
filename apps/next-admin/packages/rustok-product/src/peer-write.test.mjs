/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */
import test from 'node:test';
import assert from 'node:assert/strict';
import {
  isProductPeerWriteMessage,
  publishProductPeerWrite,
  subscribeProductPeerWrites
} from './peer-write.ts';

const scope = {
  tenantId: '11111111-1111-1111-1111-111111111111',
  actorId: '22222222-2222-2222-2222-222222222222'
};
const productId = '33333333-3333-3333-3333-333333333333';
const message = {
  kind: 'confirmed-write',
  ...scope,
  productId,
  senderId: '44444444-4444-4444-4444-444444444444'
};

test('peer messages accept only the exact bounded identity contract', () => {
  assert.equal(isProductPeerWriteMessage(message), true);
  assert.equal(
    isProductPeerWriteMessage({ ...message, payload: 'secret' }),
    false
  );
  assert.equal(
    isProductPeerWriteMessage({ ...message, productId: 'not-a-uuid' }),
    false
  );
  assert.equal(
    isProductPeerWriteMessage({ ...message, kind: 'pending-write' }),
    false
  );
  assert.equal(isProductPeerWriteMessage(null), false);
  assert.equal(isProductPeerWriteMessage([]), false);
});

test('matching confirmed writes fence another tab once and ignore self', () => {
  const oldWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  const oldChannel = Object.getOwnPropertyDescriptor(
    globalThis,
    'BroadcastChannel'
  );
  const listeners = new Set();
  class FakeBroadcastChannel {
    constructor(_name) {}
    addEventListener(_name, listener) {
      listeners.add(listener);
    }
    removeEventListener(_name, listener) {
      listeners.delete(listener);
    }
    postMessage(data) {
      for (const listener of [...listeners]) listener({ data });
    }
    close() {}
  }
  const tab = (id) => ({
    crypto: { randomUUID: () => id },
    __rustokProductWriteTabId: id
  });
  try {
    Object.defineProperty(globalThis, 'BroadcastChannel', {
      configurable: true,
      value: FakeBroadcastChannel
    });
    Object.defineProperty(globalThis, 'window', {
      configurable: true,
      value: tab('55555555-5555-4555-8555-555555555555')
    });
    let conflicts = 0;
    const dispose = subscribeProductPeerWrites(scope, productId, () => {
      conflicts++;
    });
    assert.equal(publishProductPeerWrite(scope, productId), true);
    assert.equal(conflicts, 0);
    Object.defineProperty(globalThis, 'window', {
      configurable: true,
      value: tab('66666666-6666-4666-8666-666666666666')
    });
    assert.equal(publishProductPeerWrite(scope, productId), true);
    assert.equal(conflicts, 1);
    assert.equal(publishProductPeerWrite(scope, productId), true);
    assert.equal(conflicts, 1);
    dispose();
  } finally {
    listeners.clear();
    if (oldWindow) Object.defineProperty(globalThis, 'window', oldWindow);
    else delete globalThis.window;
    if (oldChannel)
      Object.defineProperty(globalThis, 'BroadcastChannel', oldChannel);
    else delete globalThis.BroadcastChannel;
  }
});
