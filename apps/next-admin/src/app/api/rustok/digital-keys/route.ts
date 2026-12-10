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
  let body: Uint8Array<ArrayBuffer> | undefined;
  if (write) {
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

  const search = new URL(request.url).searchParams;
  const view = search.get('view');
  if (
    view !== null &&
    (write || view !== 'orders' || search.getAll('view').length !== 1)
  ) {
    return failure(400, 'BAD_USER_INPUT');
  }
  search.delete('view');
  const resource = write ? 'imports' : view === 'orders' ? 'invoices' : 'units';
  const query = search.toString();
  try {
    const upstream = await fetch(
      `${RUSTOK_API_BASE_URL}/api/digital-keys/${resource}?${query}`,
      {
        method: request.method,
        headers: admission.headers,
        body,
        cache: 'no-store',
        redirect: 'error'
      }
    );
    return new Response(upstream.body, {
      status: upstream.status,
      headers: {
        ...NO_STORE,
        'content-type':
          upstream.headers.get('content-type') ?? 'application/json'
      }
    });
  } catch {
    return failure(503, 'SERVICE_UNAVAILABLE');
  }
}

export const GET = forward;
export const POST = forward;
