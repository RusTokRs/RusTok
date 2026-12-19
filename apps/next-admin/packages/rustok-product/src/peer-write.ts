/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import type { ProductWriteScope } from './write-attempt';

export const PRODUCT_PEER_WRITE_CHANNEL = 'rustok:product-writes:v1';
const TAB_ID_PROPERTY = '__rustokProductWriteTabId';
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const MESSAGE_KEYS = [
  'actorId',
  'kind',
  'productId',
  'senderId',
  'tenantId'
].sort();

export interface ProductPeerWriteMessage {
  kind: 'confirmed-write';
  tenantId: string;
  actorId: string;
  productId: string;
  senderId: string;
}

export function isProductPeerWriteMessage(
  value: unknown
): value is ProductPeerWriteMessage {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
  const message = value as Record<string, unknown>;
  const keys = Object.keys(message).sort();
  return (
    keys.length === MESSAGE_KEYS.length &&
    keys.every((key, index) => key === MESSAGE_KEYS[index]) &&
    message.kind === 'confirmed-write' &&
    typeof message.tenantId === 'string' &&
    UUID.test(message.tenantId) &&
    typeof message.actorId === 'string' &&
    UUID.test(message.actorId) &&
    typeof message.productId === 'string' &&
    UUID.test(message.productId) &&
    typeof message.senderId === 'string' &&
    UUID.test(message.senderId)
  );
}

function tabId(): string | null {
  if (typeof window === 'undefined') return null;
  const host = window as unknown as Record<string, unknown>;
  const existing = host[TAB_ID_PROPERTY];
  if (existing !== undefined)
    return typeof existing === 'string' && UUID.test(existing)
      ? existing
      : null;
  try {
    const generated = window.crypto.randomUUID();
    Object.defineProperty(host, TAB_ID_PROPERTY, {
      value: generated,
      configurable: false,
      enumerable: false,
      writable: false
    });
    return host[TAB_ID_PROPERTY] === generated ? generated : null;
  } catch {
    return null;
  }
}

type ProductPeerScope = Pick<ProductWriteScope, 'tenantId' | 'actorId'>;

/** Advisory only: the Product owner's expected-revision check remains authoritative. */
export function publishProductPeerWrite(
  scope: ProductPeerScope,
  productId: string
): boolean {
  if (
    typeof window === 'undefined' ||
    typeof BroadcastChannel === 'undefined' ||
    !UUID.test(scope.tenantId) ||
    !UUID.test(scope.actorId) ||
    !UUID.test(productId)
  )
    return false;
  const senderId = tabId();
  if (!senderId) return false;
  let channel: BroadcastChannel | null = null;
  try {
    channel = new BroadcastChannel(PRODUCT_PEER_WRITE_CHANNEL);
    channel.postMessage({
      kind: 'confirmed-write',
      tenantId: scope.tenantId,
      actorId: scope.actorId,
      productId,
      senderId
    } satisfies ProductPeerWriteMessage);
    channel.close();
    return true;
  } catch {
    channel?.close();
    return false;
  }
}

export function subscribeProductPeerWrites(
  scope: ProductPeerScope,
  productId: string,
  onConflict: (message: ProductPeerWriteMessage) => void
): () => void {
  if (
    typeof window === 'undefined' ||
    typeof BroadcastChannel === 'undefined' ||
    !UUID.test(scope.tenantId) ||
    !UUID.test(scope.actorId) ||
    !UUID.test(productId)
  )
    return () => {};
  const senderId = tabId();
  if (!senderId) return () => {};
  let channel: BroadcastChannel;
  try {
    channel = new BroadcastChannel(PRODUCT_PEER_WRITE_CHANNEL);
  } catch {
    return () => {};
  }
  let conflicted = false;
  const receive = (event: MessageEvent<unknown>) => {
    if (conflicted || !isProductPeerWriteMessage(event.data)) return;
    const message = event.data;
    if (
      message.senderId === senderId ||
      message.tenantId !== scope.tenantId ||
      message.actorId !== scope.actorId ||
      message.productId !== productId
    )
      return;
    conflicted = true;
    onConflict(message);
  };
  channel.addEventListener('message', receive);
  return () => {
    channel.removeEventListener('message', receive);
    channel.close();
  };
}
