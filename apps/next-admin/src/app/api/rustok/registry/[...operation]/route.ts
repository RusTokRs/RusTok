import {
  isSameOriginRequest,
  markAdminSessionAdmissionFailure
} from '@/shared/api/auth-session';
import {
  gatewaySessionHeaders,
  MAX_BODY_BYTES,
  readBoundedBody,
  RUSTOK_API_BASE_URL
} from '@/shared/api/gateway-server';

const publishCommands = new Set([
  'validate',
  'approve',
  'reject',
  'request-changes',
  'hold',
  'resume'
]);
const releaseCommands = new Set(['owner-transfer', 'yank', 'unyank']);
const publishRequestId = /^[a-zA-Z0-9_-]{1,128}$/;
const uuid = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i;

type Context = { params: Promise<{ operation: string[] }> };

function errorResponse(
  status: number,
  code: string,
  message: string
): Response {
  return Response.json(
    { code, message },
    {
      status,
      headers: { 'cache-control': 'no-store' }
    }
  );
}

async function forwardRegistryOperation(
  request: Request,
  context: Context
): Promise<Response> {
  if (
    !isSameOriginRequest(
      request.url,
      request.headers.get('origin'),
      request.headers.get('referer')
    )
  ) {
    return errorResponse(
      403,
      'FORBIDDEN',
      'Cross-origin registry requests are not allowed.'
    );
  }

  const operation = (await context.params).operation;
  const [resource, requestId, command] = operation;
  const read =
    request.method === 'GET' &&
    operation.length === 2 &&
    resource === 'publish' &&
    publishRequestId.test(requestId);
  const write =
    request.method === 'POST' &&
    ((operation.length === 1 && releaseCommands.has(resource)) ||
      (operation.length === 3 &&
        resource === 'publish' &&
        publishRequestId.test(requestId) &&
        publishCommands.has(command)));
  if (!read && !write)
    return errorResponse(404, 'NOT_FOUND', 'Registry operation not found.');

  let body: string | undefined;
  let idempotencyKey: string | null = null;
  if (write) {
    const contentType = request.headers
      .get('content-type')
      ?.split(';', 1)[0]
      .trim()
      .toLowerCase();
    if (contentType !== 'application/json') {
      return errorResponse(
        415,
        'BAD_USER_INPUT',
        'Registry writes require application/json.'
      );
    }
    idempotencyKey = request.headers.get('idempotency-key');
    if (!idempotencyKey || !uuid.test(idempotencyKey)) {
      return errorResponse(
        400,
        'BAD_USER_INPUT',
        'A UUID idempotency key is required.'
      );
    }
    if (Number(request.headers.get('content-length')) > MAX_BODY_BYTES) {
      return errorResponse(
        413,
        'PAYLOAD_TOO_LARGE',
        'Registry request is too large.'
      );
    }
    const payload = await readBoundedBody(request);
    if (payload === null)
      return errorResponse(
        413,
        'PAYLOAD_TOO_LARGE',
        'Registry request is too large.'
      );
    body = payload;
  }

  const admission = await gatewaySessionHeaders(request, {
    requireSession: true
  });
  if ('error' in admission) {
    const { status, code, message } = admission.error;
    return markAdminSessionAdmissionFailure(
      errorResponse(status, code, message),
      admission.error
    );
  }
  if (idempotencyKey) admission.headers.set('idempotency-key', idempotencyKey);

  let upstream: Response;
  try {
    upstream = await fetch(
      RUSTOK_API_BASE_URL + '/v2/catalog/' + operation.join('/'),
      {
        method: request.method,
        headers: admission.headers,
        body,
        cache: 'no-store',
        redirect: 'error'
      }
    );
  } catch {
    return errorResponse(
      503,
      'SERVICE_UNAVAILABLE',
      'Registry request outcome is unknown. Check its status before retrying.'
    );
  }
  return new Response(upstream.body, {
    status: upstream.status,
    headers: {
      'cache-control': 'no-store',
      'content-type': upstream.headers.get('content-type') ?? 'application/json'
    }
  });
}

export const GET = forwardRegistryOperation;
export const POST = forwardRegistryOperation;
