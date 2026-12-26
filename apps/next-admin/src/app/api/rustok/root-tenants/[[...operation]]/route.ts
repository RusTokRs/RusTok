import {
  isCanonicalSessionId,
  isSameOriginRequest,
  markAdminSessionAdmissionFailure
} from '@/shared/api/auth-session';
import {
  gatewaySessionHeaders,
  readBoundedBytes,
  RUSTOK_API_BASE_URL
} from '@/shared/api/gateway-server';

type Context = { params: Promise<{ operation?: string[] }> };
const MAX_BODY_BYTES = 16 * 1024;

function failure(status: number, message: string) {
  return Response.json(
    { code: status === 403 ? 'FORBIDDEN' : 'TENANT_REQUEST_FAILED', message },
    { status, headers: { 'cache-control': 'private, no-store' } }
  );
}

function tenantPath(method: string, operation: string[]): string | undefined {
  const [tenant, section, module] = operation;
  if (operation.length === 0 && (method === 'GET' || method === 'POST')) {
    return '';
  }
  if (method === 'GET' && operation.length === 1 && tenant === 'access') {
    return '/access';
  }
  if (!isCanonicalSessionId(tenant)) return undefined;
  if (method === 'GET' && operation.length === 1) return `/${tenant}`;
  if (operation.length === 2) {
    if (method === 'PUT' && section === 'active') return `/${tenant}/active`;
    if (method === 'GET' && section === 'modules') return `/${tenant}/modules`;
  }
  if (
    (method === 'GET' || method === 'PUT') &&
    operation.length === 3 &&
    section === 'modules' &&
    /^[a-z0-9](?:[a-z0-9_]{0,46}[a-z0-9])?$/.test(module)
  ) {
    return `/${tenant}/modules/${module}`;
  }
}

async function forward(request: Request, context: Context): Promise<Response> {
  const path = tenantPath(
    request.method,
    (await context.params).operation ?? []
  );
  if (path === undefined) return failure(404, 'Tenant operation not found.');

  const upstream = new URL(`${RUSTOK_API_BASE_URL}/api/root/tenants${path}`);
  if (path === '' && request.method === 'GET') {
    const search = new URL(request.url).searchParams;
    for (const key of ['page', 'per_page']) {
      const value = search.get(key);
      if (value !== null) upstream.searchParams.set(key, value);
    }
  }

  let body: string | undefined;
  if (request.method !== 'GET') {
    if (
      !isSameOriginRequest(
        request.url,
        request.headers.get('origin'),
        request.headers.get('referer')
      )
    ) {
      return failure(403, 'Cross-origin tenant commands are forbidden.');
    }
    const contentType = request.headers.get('content-type')?.split(';', 1)[0];
    if (contentType?.trim().toLowerCase() !== 'application/json') {
      return failure(415, 'Tenant commands require application/json.');
    }
    try {
      const bytes = await readBoundedBytes(request, MAX_BODY_BYTES);
      if (bytes === null) return failure(413, 'Tenant command is too large.');
      body = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
    } catch {
      return failure(400, 'Tenant command could not be read.');
    }
  }

  const admission = await gatewaySessionHeaders(request, {
    requireSession: true
  });
  if ('error' in admission) {
    return markAdminSessionAdmissionFailure(
      failure(admission.error.status, admission.error.message),
      admission.error
    );
  }
  try {
    const response = await fetch(upstream, {
      method: request.method,
      headers: admission.headers,
      body,
      cache: 'no-store',
      redirect: 'error'
    });
    return new Response(response.body, {
      status: response.status,
      headers: {
        'cache-control': 'private, no-store',
        'content-type':
          response.headers.get('content-type') ?? 'application/json'
      }
    });
  } catch {
    return failure(503, 'Tenant operation outcome could not be confirmed.');
  }
}

export { forward as GET, forward as POST, forward as PUT };
