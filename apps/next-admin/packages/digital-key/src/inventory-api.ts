import { RUSTOK_EXPECTED_SESSION_ID_HEADER } from '@/shared/api/auth-session';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';

export type Unit = {
  id: string;
  batch_id: string;
  pool: string;
  source: string;
  location: string;
  received_at: number;
  recorded_by: string;
  currency: string;
  unit_cost: string;
  issued_at: number | null;
  sale: {
    channel: string | null;
    store_id: string;
    order_id: string;
    receipt_id: string;
    invoice_id: string;
    invoice_number: string;
    line_id: string;
    paid_at: number | null;
    approved_by: string;
    delivery_started_at: number | null;
    delivered_at: number | null;
  } | null;
};

export type UnitsPage = {
  units: Unit[];
  next_before_id: string | null;
  can_reveal: boolean;
};
export type ImportMode = 'manual' | 'file';
export const importFormats = ['csv', 'xlsx', 'xml'] as const;
type ImportFormat = (typeof importFormats)[number];
export type UnitFilters = {
  pool: string;
  salesChannel: string;
  issuedFrom: string;
  issuedThrough: string;
};
export type SaleOrder = {
  id: string;
  invoice_number: string;
  order_id: string;
  sales_channel: string | null;
  received_at: number;
  paid_at: number | null;
  approved_at: number | null;
  rejected_at: number | null;
  delivery_started_at: number | null;
  delivered_at: number | null;
};

export class InventoryError extends Error {
  constructor(readonly status: number) {
    super('Digital key operation failed');
  }
}

async function request<T>(
  scope: DashboardSessionScope,
  params: URLSearchParams,
  options: { body?: Blob; signal?: AbortSignal; method?: 'POST' } = {},
  decode: (response: Response) => Promise<T> = (response) => response.json()
): Promise<T> {
  const headers = new Headers({
    [RUSTOK_EXPECTED_SESSION_ID_HEADER]: scope.sessionId,
    'x-tenant-id': scope.tenantId,
    'x-tenant-slug': scope.tenantSlug
  });
  if (options.body) headers.set('content-type', 'application/octet-stream');
  const response = await fetch('/api/rustok/digital-keys?' + params, {
    method: options.method ?? (options.body ? 'POST' : 'GET'),
    headers,
    body: options.body,
    signal: options.signal,
    cache: 'no-store'
  });
  if (!response.ok) throw new InventoryError(response.status);
  return decode(response);
}

export function loadImportTemplate(
  scope: DashboardSessionScope,
  format: ImportFormat
) {
  return request(
    scope,
    new URLSearchParams({ view: 'template', format }),
    {},
    (response) => response.blob()
  );
}

export async function postMovement(
  scope: DashboardSessionScope,
  operation: 'receive' | 'issue',
  id: string
) {
  const receipt = await request<{ id: string }>(
    scope,
    new URLSearchParams({ view: 'accounting', operation, id }),
    { method: 'POST' }
  );
  if (typeof receipt?.id !== 'string' || !receipt.id)
    throw new InventoryError(503);
  return receipt.id;
}

export async function revealUnit(
  scope: DashboardSessionScope,
  id: string,
  signal: AbortSignal
) {
  const unit = await request<{ id: string; product_key: string }>(
    scope,
    new URLSearchParams({ view: 'reveal', id }),
    { method: 'POST', signal }
  );
  if (
    unit?.id !== id ||
    typeof unit.product_key !== 'string' ||
    unit.product_key.length === 0
  ) {
    throw new InventoryError(503);
  }
  return unit.product_key;
}

export function listUnits(
  scope: DashboardSessionScope,
  filters: UnitFilters,
  batchId: string | null,
  beforeId: string | null,
  signal: AbortSignal
) {
  const params = new URLSearchParams();
  if (filters.pool) params.set('pool', filters.pool);
  if (filters.salesChannel) params.set('sales_channel', filters.salesChannel);
  if (filters.issuedFrom) {
    params.set(
      'issued_from_ms',
      String(Date.parse(filters.issuedFrom + 'T00:00:00Z'))
    );
  }
  if (filters.issuedThrough) {
    const midnight = Date.parse(filters.issuedThrough + 'T00:00:00Z');
    params.set('issued_until_ms', String(midnight + 24 * 60 * 60 * 1000));
  }
  if (batchId) params.set('batch_id', batchId);
  if (beforeId) params.set('before_id', beforeId);
  return request<UnitsPage>(scope, params, { signal });
}

export function listOrders(
  scope: DashboardSessionScope,
  filter: { channel: string; pendingOnly: boolean; offset: number },
  signal: AbortSignal
) {
  const params = new URLSearchParams({
    view: 'orders',
    offset: String(filter.offset),
    pending_only: String(filter.pendingOnly)
  });
  if (filter.channel) params.set('sales_channel', filter.channel);
  return request<SaleOrder[]>(scope, params, { signal });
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
    const extension = file.name.split('.').at(-1)?.toLowerCase();
    const format = importFormats.find((format) => format === extension);
    if (!format) throw new InventoryError(400);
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
