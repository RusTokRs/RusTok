import { RUSTOK_EXPECTED_SESSION_ID_HEADER } from '@/shared/api/auth-session';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';

export type Unit = {
  id: string;
  batch_id: string;
  pool: string;
  source: string;
  location: string;
  received_at: number;
  currency: string;
  unit_cost: string;
  issued_at: number | null;
  sale: { channel: string | null; store_id: string; order_id: string } | null;
};

export type UnitsPage = { units: Unit[]; next_before_id: string | null };
export type ImportMode = 'manual' | 'file';

export class InventoryError extends Error {
  constructor(readonly status: number) {
    super('Digital key operation failed');
  }
}

async function request<T>(
  scope: DashboardSessionScope,
  params: URLSearchParams,
  options: { body?: Blob; signal?: AbortSignal } = {}
): Promise<T> {
  const headers = new Headers({
    [RUSTOK_EXPECTED_SESSION_ID_HEADER]: scope.sessionId,
    'x-tenant-id': scope.tenantId,
    'x-tenant-slug': scope.tenantSlug
  });
  if (options.body) headers.set('content-type', 'application/octet-stream');
  const response = await fetch('/api/rustok/digital-keys?' + params, {
    method: options.body ? 'POST' : 'GET',
    headers,
    body: options.body,
    signal: options.signal,
    cache: 'no-store'
  });
  if (!response.ok) throw new InventoryError(response.status);
  return response.json();
}

export function listUnits(
  scope: DashboardSessionScope,
  pool: string,
  batchId: string | null,
  beforeId: string | null,
  signal: AbortSignal
) {
  const params = new URLSearchParams();
  if (pool) params.set('pool', pool);
  if (batchId) params.set('batch_id', batchId);
  if (beforeId) params.set('before_id', beforeId);
  return request<UnitsPage>(scope, params, { signal });
}

export async function receive(
  scope: DashboardSessionScope,
  mode: ImportMode,
  id: string,
  form: FormData
) {
  const params = new URLSearchParams({ id });
  for (const field of ['pool', 'source', 'location', 'currency', 'unit_cost']) {
    params.set(field, String(form.get(field) ?? '').trim());
  }
  let body: Blob;
  if (mode === 'file') {
    const file = form.get('file');
    if (!(file instanceof File) || !file.size) throw new InventoryError(400);
    const format = file.name.split('.').at(-1)?.toLowerCase();
    if (format !== 'csv' && format !== 'xlsx' && format !== 'xml') {
      throw new InventoryError(400);
    }
    params.set('format', format);
    body = file;
  } else {
    const keys = String(form.get('keys') ?? '')
      .split(/\r?\n/)
      .filter(Boolean);
    if (keys.length === 0 || keys.length > 1000) throw new InventoryError(400);
    const rows = keys.map((key) => '"' + key.replaceAll('"', '""') + '"');
    params.set('format', 'csv');
    body = new Blob(['product_key\n', rows.join('\n')]);
  }
  if (body.size > 2 * 1024 * 1024) throw new InventoryError(413);
  const receipt = await request<{ id: string }>(scope, params, { body });
  if (receipt.id !== id) throw new InventoryError(503);
  return { id, pool: params.get('pool') ?? '' };
}
