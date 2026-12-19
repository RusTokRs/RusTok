/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */
import type {
  ProductWriteOutcome,
  ProductWriteScope
} from './write-attempt.ts';
import { publishProductPeerWrite } from './peer-write.ts';

export const CATALOG_RECOVERY_QUERY = 'catalog_recovery';
export const MAX_CATALOG_BATCH = 256;
export const CATALOG_RECOVERY_UNAVAILABLE =
  'Catalog recovery is unavailable. Restore the saved operation before continuing.';
export type CatalogOperation = 'ACTIVE' | 'DRAFT' | 'ARCHIVED' | 'DELETE';
type ItemState = 'pending' | 'confirmed' | 'rejected';
export type CatalogItem = { id: string; key: string; state: ItemState };
export type CatalogBatch = {
  scope: ProductWriteScope;
  documentIntent: string;
  intent: string;
  locale: string;
  operation: CatalogOperation;
  items: CatalogItem[];
};
export interface CatalogBatchDriver {
  read(): CatalogBatch | null;
  write(next: CatalogBatch, expected: CatalogBatch | null): void;
}
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const keyUuid =
  /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const id = (value: unknown): value is string =>
  typeof value === 'string' &&
  uuid.test(value) &&
  value !== '00000000-0000-0000-0000-000000000000';
const key = (value: unknown): value is string =>
  typeof value === 'string' && keyUuid.test(value);
const object = (value: unknown): value is Record<string, unknown> =>
  !!value && typeof value === 'object' && !Array.isArray(value);
const exact = (value: Record<string, unknown>, keys: string[]) =>
  Object.keys(value).length === keys.length &&
  keys.every((k) => Object.hasOwn(value, k));
const validOperation = (value: unknown): value is CatalogOperation =>
  value === 'ACTIVE' ||
  value === 'DRAFT' ||
  value === 'ARCHIVED' ||
  value === 'DELETE';
const validScope = (scope: ProductWriteScope) =>
  id(scope.tenantId) && id(scope.actorId);
const validLocale = (value: unknown): value is string =>
  typeof value === 'string' && value.length > 0 && value.length <= 32;
const same = (left: unknown, right: unknown) =>
  JSON.stringify(left) === JSON.stringify(right);
function fail(): never {
  throw new Error(CATALOG_RECOVERY_UNAVAILABLE);
}

export const catalogStorageKey = (scope: ProductWriteScope) =>
  `rustok.product.catalog_attempt:${JSON.stringify([scope.tenantId, scope.actorId])}`;

// A stable lock, independent of editor document intent, covers all Product
// journal writes for this tenant/actor on this origin.
export const productWriteLockName = (scope: ProductWriteScope) =>
  `rustok.product.write_scope:${JSON.stringify([scope.tenantId, scope.actorId])}`;

export async function withProductWriteLock<T>(
  scope: ProductWriteScope,
  work: () => Promise<T>
): Promise<T> {
  if (!window.isSecureContext || !navigator.locks) fail();
  return navigator.locks.request(
    productWriteLockName(scope),
    { mode: 'exclusive', ifAvailable: true },
    async (lock) => {
      if (!lock) fail();
      return work();
    }
  );
}

export function decodeCatalogBatch(
  raw: string,
  scope: ProductWriteScope
): CatalogBatch {
  if (!validScope(scope) || raw.length > 2 * 1024 * 1024) fail();
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    fail();
  }
  if (
    !object(value) ||
    !exact(value, [
      'scope',
      'documentIntent',
      'intent',
      'locale',
      'operation',
      'items'
    ]) ||
    !object(value.scope) ||
    !exact(value.scope, ['tenantId', 'actorId']) ||
    value.scope.tenantId !== scope.tenantId ||
    value.scope.actorId !== scope.actorId ||
    !key(value.documentIntent) ||
    !key(value.intent) ||
    !validLocale(value.locale) ||
    !validOperation(value.operation) ||
    !Array.isArray(value.items) ||
    value.items.length === 0 ||
    value.items.length > MAX_CATALOG_BATCH
  )
    fail();
  const ids = new Set<string>(),
    keys = new Set<string>();
  let pendingSeen = false;
  for (const item of value.items) {
    if (
      !object(item) ||
      !exact(item, ['id', 'key', 'state']) ||
      !id(item.id) ||
      !key(item.key) ||
      ids.has(item.id) ||
      keys.has(item.key) ||
      (item.state !== 'pending' &&
        item.state !== 'confirmed' &&
        item.state !== 'rejected')
    )
      fail();
    if (item.state === 'pending') pendingSeen = true;
    else if (pendingSeen) fail();
    ids.add(item.id);
    keys.add(item.key);
  }
  return value as unknown as CatalogBatch;
}
export function readCatalogBatch(
  scope: ProductWriteScope,
  storage: Pick<Storage, 'getItem'>
): CatalogBatch | null {
  const raw = storage.getItem(catalogStorageKey(scope));
  return raw === null ? null : decodeCatalogBatch(raw, scope);
}
export function firstPending(
  batch: CatalogBatch | null
): CatalogItem | undefined {
  return batch?.items.find((item) => item.state === 'pending');
}
export function catalogBlocksProduct(
  scope: ProductWriteScope,
  resource: string,
  storage: Pick<Storage, 'getItem'>
): boolean {
  return (
    readCatalogBatch(scope, storage)?.items.some(
      (item) => item.id === resource && item.state === 'pending'
    ) ?? false
  );
}
export function validCatalogTargets(ids: string[]): boolean {
  return (
    ids.length > 0 &&
    ids.length <= MAX_CATALOG_BATCH &&
    ids.every(id) &&
    new Set(ids).size === ids.length
  );
}
export function beginCatalogBatch(
  scope: ProductWriteScope,
  locale: string,
  operation: CatalogOperation,
  ids: string[],
  previous: CatalogBatch | null = null
): CatalogBatch {
  if (
    !validScope(scope) ||
    !validLocale(locale) ||
    !validOperation(operation) ||
    !validCatalogTargets(ids) ||
    firstPending(previous) ||
    (previous &&
      (previous.scope.tenantId !== scope.tenantId ||
        previous.scope.actorId !== scope.actorId))
  )
    fail();
  return {
    scope: { tenantId: scope.tenantId, actorId: scope.actorId },
    documentIntent: previous?.documentIntent ?? crypto.randomUUID(),
    intent: crypto.randomUUID(),
    locale,
    operation,
    items: [...ids]
      .sort()
      .map((id) => ({ id, key: crypto.randomUUID(), state: 'pending' }))
  };
}

export function settleCatalogItem(
  batch: CatalogBatch,
  itemKey: string,
  state: 'confirmed' | 'rejected'
): CatalogBatch {
  const item = firstPending(batch);
  if (
    !item ||
    item.key !== itemKey ||
    (state !== 'confirmed' && state !== 'rejected')
  )
    fail();
  return {
    ...batch,
    items: batch.items.map((old) =>
      old.key === itemKey ? { ...old, state } : old
    )
  };
}

function validTransition(
  expected: CatalogBatch | null,
  next: CatalogBatch
): boolean {
  if (!firstPending(expected))
    return (
      next.items.every((item) => item.state === 'pending') &&
      next.intent !== expected?.intent &&
      (!expected || next.documentIntent === expected.documentIntent)
    );
  const item = firstPending(expected)!;
  return (
    same(next, settleCatalogItem(expected!, item.key, 'confirmed')) ||
    same(next, settleCatalogItem(expected!, item.key, 'rejected'))
  );
}

/** The storage slot survives filters and reload; a supplied URL marker may never silently switch batches. */
export function browserCatalogBatch(
  scope: ProductWriteScope
): CatalogBatchDriver {
  if (!window.isSecureContext || !navigator.locks || !validScope(scope)) fail();
  const storage = window.localStorage;
  const path = new URL(window.location.href).pathname;
  const read = () => {
    const url = new URL(window.location.href);
    const markers = url.searchParams.getAll(CATALOG_RECOVERY_QUERY);
    const saved = readCatalogBatch(scope, storage);
    if (
      url.pathname !== path ||
      markers.length > 1 ||
      (markers.length === 1 &&
        (!key(markers[0]) || markers[0] !== saved?.documentIntent))
    )
      fail();
    if (saved && markers.length === 0) {
      url.searchParams.set(CATALOG_RECOVERY_QUERY, saved.documentIntent);
      window.history.replaceState(window.history.state, '', url);
      const attached = new URL(window.location.href).searchParams.getAll(
        CATALOG_RECOVERY_QUERY
      );
      if (attached.length !== 1 || attached[0] !== saved.documentIntent) fail();
    }
    return saved;
  };
  const write = (next: CatalogBatch, expected: CatalogBatch | null) => {
    const canonical = decodeCatalogBatch(JSON.stringify(next), scope);
    if (!same(read(), expected) || !validTransition(expected, canonical))
      fail();
    const raw = JSON.stringify(canonical);
    storage.setItem(catalogStorageKey(scope), raw);
    if (storage.getItem(catalogStorageKey(scope)) !== raw) fail();
    const url = new URL(window.location.href);
    url.searchParams.set(CATALOG_RECOVERY_QUERY, canonical.documentIntent);
    window.history.replaceState(window.history.state, '', url);
    if (!same(read(), canonical)) fail();
  };
  return { read, write };
}

export async function resumeCatalogBatch(
  driver: CatalogBatchDriver,
  original: CatalogBatch,
  send: (
    batch: CatalogBatch,
    item: CatalogItem
  ) => Promise<ProductWriteOutcome>,
  current: () => boolean,
  changed: (batch: CatalogBatch) => void
): Promise<string | null> {
  let pending = original;
  while (firstPending(pending)) {
    if (!current() || !same(driver.read(), pending)) fail();
    const item = firstPending(pending)!;
    let outcome: ProductWriteOutcome;
    try {
      outcome = await send(pending, item);
    } catch {
      if (!current() || !same(driver.read(), pending)) fail();
      return 'Product operation outcome is unknown.';
    }
    if (!current() || !same(driver.read(), pending)) fail();
    let state: 'confirmed' | 'rejected';
    if (
      outcome?.status === 'confirmed' &&
      outcome.value?.id === item.id &&
      (pending.operation === 'DELETE'
        ? outcome.value.revision === null
        : Number.isInteger(outcome.value.revision) &&
          outcome.value.revision !== null &&
          outcome.value.revision >= 0 &&
          outcome.value.revision <= 2147483647)
    ) {
      state = 'confirmed';
    } else if (
      outcome?.status === 'rejected' &&
      typeof outcome.code === 'string' &&
      outcome.code &&
      typeof outcome.message === 'string'
    ) {
      state = 'rejected';
    } else
      return outcome?.status === 'unknown' &&
        typeof outcome.message === 'string'
        ? outcome.message
        : 'Product operation outcome is unknown.';
    const next = settleCatalogItem(pending, item.key, state);
    driver.write(next, pending);
    if (state === 'confirmed') publishProductPeerWrite(pending.scope, item.id);
    pending = next;
    changed(next);
  }
  return null;
}
