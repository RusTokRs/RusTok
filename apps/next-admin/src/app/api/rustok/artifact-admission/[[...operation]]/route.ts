import {
  isSameOriginRequest,
  markAdminSessionAdmissionFailure
} from '@/shared/api/auth-session';
import {
  gatewaySessionHeaders,
  readBoundedBytes,
  RUSTOK_API_BASE_URL
} from '@/shared/api/gateway-server';

const MAX_BODY_BYTES = 8 * 1024;
type Context = { params: Promise<{ operation?: string[] }> };

function failure(status: number, code: string, message: string) {
  return Response.json(
    { code, message },
    {
      status,
      headers: { 'cache-control': 'no-store' }
    }
  );
}

// Only the two operator endpoints are proxied; the gateway derives the
// effective tenant and direct credential from the current authenticated session.
export async function POST(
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
    return failure(
      403,
      'FORBIDDEN',
      'Cross-origin admission requests are not allowed.'
    );
  }
  const operation = (await context.params).operation ?? [];
  const preview = operation.length === 1 && operation[0] === 'preview';
  if (operation.length !== 0 && !preview) {
    return failure(404, 'NOT_FOUND', 'Artifact admission operation not found.');
  }
  if (
    request.headers
      .get('content-type')
      ?.split(';', 1)[0]
      .trim()
      .toLowerCase() !== 'application/json'
  ) {
    return failure(
      415,
      'BAD_USER_INPUT',
      'Admission requests require application/json.'
    );
  }
  if (Number(request.headers.get('content-length')) > MAX_BODY_BYTES) {
    return failure(
      413,
      'PAYLOAD_TOO_LARGE',
      'Artifact admission request is too large.'
    );
  }
  let body: string;
  try {
    const bytes = await readBoundedBytes(request, MAX_BODY_BYTES);
    if (bytes === null)
      return failure(
        413,
        'PAYLOAD_TOO_LARGE',
        'Artifact admission request is too large.'
      );
    body = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  } catch {
    return failure(
      400,
      'BAD_USER_INPUT',
      'Artifact admission request could not be read.'
    );
  }
  const admission = await gatewaySessionHeaders(request, {
    requireSession: true
  });
  if ('error' in admission) {
    const { status, code, message } = admission.error;
    return markAdminSessionAdmissionFailure(
      failure(status, code, message),
      admission.error
    );
  }
  try {
    const upstream = await fetch(
      RUSTOK_API_BASE_URL +
        '/api/modules/artifact-admission' +
        (preview ? '/preview' : ''),
      {
        method: 'POST',
        headers: admission.headers,
        body,
        cache: 'no-store',
        redirect: 'error'
      }
    );
    return new Response(upstream.body, {
      status: upstream.status,
      headers: {
        'cache-control': 'no-store',
        'content-type':
          upstream.headers.get('content-type') ?? 'application/json'
      }
    });
  } catch {
    return failure(
      503,
      'SERVICE_UNAVAILABLE',
      'Artifact admission outcome is not confirmed.'
    );
  }
}
