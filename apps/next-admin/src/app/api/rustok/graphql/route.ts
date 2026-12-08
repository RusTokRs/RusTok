import {
  ADMIN_GRAPHQL_DISPATCH_HEADER,
  RUSTOK_AUTH_ADMISSION_HEADER,
  RUSTOK_DIRECT_SESSION_UNAVAILABLE,
  isSameOriginRequest,
  markAdminSessionAdmissionFailure,
  markAdminSignInRequired,
  type AdminGraphqlDispatch
} from '@/shared/api/auth-session';
import {
  gatewaySessionHeaders,
  MAX_BODY_BYTES,
  readBoundedBody,
  RUSTOK_API_BASE_URL
} from '@/shared/api/gateway-server';

const GRAPHQL_URL = RUSTOK_API_BASE_URL + '/api/graphql';
const HOST_AUTHORITY_TOKEN_HEADER = 'x-rustok-host-token';

function graphQLError(
  code: string,
  message: string,
  status: number,
  dispatch: AdminGraphqlDispatch = 'not-forwarded',
  retryable = false
): Response {
  return Response.json(
    {
      errors: [{ message, extensions: { code, retryable } }]
    },
    {
      status,
      headers: {
        'cache-control': 'no-store',
        [ADMIN_GRAPHQL_DISPATCH_HEADER]: dispatch
      }
    }
  );
}

export async function POST(request: Request): Promise<Response> {
  if (
    !isSameOriginRequest(
      request.url,
      request.headers.get('origin'),
      request.headers.get('referer')
    )
  ) {
    return graphQLError(
      'FORBIDDEN',
      'Cross-origin GraphQL requests are not allowed',
      403
    );
  }

  const contentType = (request.headers.get('content-type') ?? '')
    .split(';', 1)[0]
    .trim()
    .toLowerCase();
  if (contentType !== 'application/json') {
    return graphQLError(
      'BAD_USER_INPUT',
      'GraphQL requests must use application/json',
      415
    );
  }

  const declaredLength = Number(request.headers.get('content-length') ?? 0);
  if (Number.isFinite(declaredLength) && declaredLength > MAX_BODY_BYTES) {
    return graphQLError(
      'PAYLOAD_TOO_LARGE',
      'GraphQL request body is too large',
      413
    );
  }

  const body = await readBoundedBody(request);
  if (body === null) {
    return graphQLError(
      'PAYLOAD_TOO_LARGE',
      'GraphQL request body is too large',
      413
    );
  }

  let admission: Awaited<ReturnType<typeof gatewaySessionHeaders>>;
  try {
    admission = await gatewaySessionHeaders(request);
  } catch {
    return graphQLError(
      'SERVICE_UNAVAILABLE',
      'Session could not be checked; the operation was not forwarded.',
      503,
      'not-forwarded',
      true
    );
  }
  if ('error' in admission) {
    const { code, message, status, retryable } = admission.error;
    const response = graphQLError(
      code,
      message,
      status,
      'not-forwarded',
      retryable
    );
    return markAdminSessionAdmissionFailure(response, admission.error);
  }
  // An operator ingress may attach a per-operator credential. Only the
  // upstream authority policy can authenticate it or grant host privileges.
  const hostToken = request.headers.get(HOST_AUTHORITY_TOKEN_HEADER);
  if (hostToken && admission.headers.has('authorization')) {
    admission.headers.set(HOST_AUTHORITY_TOKEN_HEADER, hostToken);
  }
  // Constructed only after isSameOriginRequest approved the browser request.
  // Never copy an inbound value for this server-to-server assertion.
  admission.headers.set('x-rustok-admin-origin-verified', '1');
  let upstream: Response;
  try {
    upstream = await fetch(GRAPHQL_URL, {
      method: 'POST',
      headers: admission.headers,
      body,
      cache: 'no-store',
      redirect: 'error'
    });
  } catch {
    return graphQLError(
      'SERVICE_UNAVAILABLE',
      'GraphQL request outcome is unknown; inspect current state before retrying.',
      503,
      'unknown'
    );
  }

  // Only the owner middleware's typed 401 can prove the direct lineage
  // ended before GraphQL execution. Never infer this from an arbitrary 401.
  if (
    admission.headers.has('authorization') &&
    upstream.status === 401 &&
    upstream.headers.get(RUSTOK_AUTH_ADMISSION_HEADER) ===
      RUSTOK_DIRECT_SESSION_UNAVAILABLE
  ) {
    void upstream.body?.cancel().catch(() => undefined);
    return markAdminSignInRequired(
      graphQLError(
        'UNAUTHORIZED',
        'The session is no longer active. Sign in again.',
        401,
        'not-executed'
      )
    );
  }

  return new Response(upstream.body, {
    status: upstream.status,
    statusText: upstream.statusText,
    headers: {
      'cache-control': 'no-store',
      'content-type': upstream.headers.get('content-type') ?? 'application/json'
    }
  });
}
