import {
  isSameOriginRequest,
  markAdminSessionAdmissionFailure
} from '@/shared/api/auth-session';
import {
  gatewaySessionHeaders,
  readBoundedBytes,
  RUSTOK_API_BASE_URL
} from '@/shared/api/gateway-server';

const MAX_IMPORT_BYTES = 2 * 1024 * 1024;
const NO_STORE = { 'cache-control': 'no-store' };
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

function failure(status: number, code: string) {
  return Response.json({ code }, { status, headers: NO_STORE });
}

async function forward(request: Request) {
  if (
    !isSameOriginRequest(
      request.url,
      request.headers.get('origin'),
      request.headers.get('referer')
    )
  ) {
    return failure(403, 'FORBIDDEN');
  }
  const admission = await gatewaySessionHeaders(request, {
    requireSession: true
  });
  if ('error' in admission) {
    return markAdminSessionAdmissionFailure(
      failure(admission.error.status, admission.error.code),
      admission.error
    );
  }
  const write = request.method === 'POST';
  const search = new URL(request.url).searchParams;
  const view = search.get('view');
  let resource: string;
  if (view === 'workspace') {
    if (write || search.size !== 1) return failure(400, 'BAD_USER_INPUT');
    resource = 'workspace';
  } else if (view === 'order') {
    const id = search.get('id');
    const decision = search.get('decision');
    if (
      !id ||
      !UUID.test(id) ||
      request.body !== null ||
      (write
        ? search.size !== 3 || (decision !== 'approve' && decision !== 'reject')
        : search.size !== 2)
    )
      return failure(400, 'BAD_USER_INPUT');
    resource = write ? `invoices/${id}/${decision}` : `invoices/${id}`;
    search.delete('id');
    search.delete('decision');
  } else if (view === 'template') {
    const format = search.get('format');
    if (
      write ||
      search.size !== 2 ||
      (format !== 'csv' && format !== 'xlsx' && format !== 'xml')
    ) {
      return failure(400, 'BAD_USER_INPUT');
    }
    resource = `imports/template/${format}`;
    search.delete('format');
  } else if (view === 'accounting') {
    const operation = search.get('operation');
    const id = search.get('id');
    if (
      !write ||
      search.size !== 3 ||
      request.body !== null ||
      (operation !== 'receive' && operation !== 'issue') ||
      !id ||
      !UUID.test(id)
    ) {
      return failure(400, 'BAD_USER_INPUT');
    }
    resource = `accounting/${operation}/${id}`;
    search.delete('operation');
    search.delete('id');
  } else if (view === 'reveal') {
    const id = search.get('id');
    if (
      !write ||
      search.size !== 2 ||
      request.body !== null ||
      !id ||
      !UUID.test(id)
    ) {
      return failure(400, 'BAD_USER_INPUT');
    }
    resource = `units/${id}/reveal`;
    search.delete('id');
  } else {
    if (
      view !== null &&
      (write || view !== 'orders' || search.getAll('view').length !== 1)
    ) {
      return failure(400, 'BAD_USER_INPUT');
    }
    resource = write ? 'imports' : view === 'orders' ? 'invoices' : 'units';
  }
  search.delete('view');
  let body: Uint8Array<ArrayBuffer> | undefined;
  if (resource === 'imports') {
    if (request.headers.get('content-type') !== 'application/octet-stream') {
      return failure(415, 'BAD_USER_INPUT');
    }
    if (Number(request.headers.get('content-length')) > MAX_IMPORT_BYTES) {
      return failure(413, 'PAYLOAD_TOO_LARGE');
    }
    const bytes = await readBoundedBytes(request, MAX_IMPORT_BYTES);
    if (bytes === null) return failure(413, 'PAYLOAD_TOO_LARGE');
    body = bytes;
    admission.headers.set('content-type', 'application/octet-stream');
  }

  const query = search.toString();
  try {
    const upstream = await fetch(
      `${RUSTOK_API_BASE_URL}/api/digital-keys/${resource}${query ? `?${query}` : ''}`,
      {
        method: request.method,
        headers: admission.headers,
        body,
        cache: 'no-store',
        redirect: 'error'
      }
    );
    const headers = new Headers({
      ...NO_STORE,
      'content-type': upstream.headers.get('content-type') ?? 'application/json'
    });
    if (view === 'template' && upstream.ok) {
      const attachment = upstream.headers.get('content-disposition');
      if (attachment) headers.set('content-disposition', attachment);
    }
    return new Response(upstream.body, {
      status: upstream.status,
      headers
    });
  } catch {
    return failure(503, 'SERVICE_UNAVAILABLE');
  }
}

export const GET = forward;
export const POST = forward;
