import { isSameOriginRequest } from '@/shared/api/auth-session';
import {
  readBoundedBody,
  RUSTOK_API_BASE_URL
} from '@/shared/api/gateway-server';

export const runtime = 'nodejs';
export const dynamic = 'force-dynamic';

type LifecycleAction =
  | 'request-verification'
  | 'confirm-verification'
  | 'request-password-reset'
  | 'confirm-password-reset'
  | 'accept-invite';

type ParsedAction = {
  action: LifecycleAction;
  tenantSlug: string;
  path: string;
  payload: Record<string, string>;
};

function json(status: number, body: Record<string, string>): Response {
  return Response.json(body, {
    status,
    headers: { 'cache-control': 'no-store' }
  });
}

function parseAction(value: unknown): ParsedAction | null {
  if (!value || typeof value !== 'object') return null;
  const body = value as Record<string, unknown>;
  const action = body.action;
  const tenantSlug =
    typeof body.tenantSlug === 'string' ? body.tenantSlug.trim() : '';
  if (!tenantSlug || tenantSlug.length > 128 || /\s/.test(tenantSlug))
    return null;

  const email = typeof body.email === 'string' ? body.email.trim() : '';
  const token = typeof body.token === 'string' ? body.token.trim() : '';
  const password = typeof body.password === 'string' ? body.password : '';

  switch (action) {
    case 'request-verification':
      if (!email || email.length > 254) return null;
      return {
        action,
        tenantSlug,
        path: '/api/auth/verify/request',
        payload: { email }
      };
    case 'confirm-verification':
      if (!token || token.length > 8192) return null;
      return {
        action,
        tenantSlug,
        path: '/api/auth/verify/confirm',
        payload: { token }
      };
    case 'request-password-reset':
      if (!email || email.length > 254) return null;
      return {
        action,
        tenantSlug,
        path: '/api/auth/reset/request',
        payload: { email }
      };
    case 'accept-invite': {
      const name = typeof body.name === 'string' ? body.name.trim() : '';
      if (
        (body.name !== undefined && typeof body.name !== 'string') ||
        name.length > 1024 ||
        !token ||
        token.length > 8192 ||
        !password ||
        password.length > 1024
      ) {
        return null;
      }
      return {
        action,
        tenantSlug,
        path: '/api/auth/invite/accept',
        payload: { token, password, ...(name ? { name } : {}) }
      };
    }
    case 'confirm-password-reset':
      if (
        !token ||
        token.length > 8192 ||
        !password ||
        password.length > 1024
      ) {
        return null;
      }
      return {
        action,
        tenantSlug,
        path: '/api/auth/reset/confirm',
        payload: { token, password }
      };
    default:
      return null;
  }
}

export async function POST(request: Request): Promise<Response> {
  if (
    !isSameOriginRequest(
      request.url,
      request.headers.get('origin'),
      request.headers.get('referer')
    )
  ) {
    return json(403, { status: 'rejected', code: 'FORBIDDEN' });
  }

  const contentType = request.headers
    .get('content-type')
    ?.split(';', 1)[0]
    ?.trim()
    .toLowerCase();
  if (contentType !== 'application/json') {
    return json(415, { status: 'rejected', code: 'UNSUPPORTED_MEDIA_TYPE' });
  }

  const raw = await readBoundedBody(request);
  if (raw === null || new TextEncoder().encode(raw).byteLength > 16_384) {
    return json(413, { status: 'rejected', code: 'PAYLOAD_TOO_LARGE' });
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return json(400, { status: 'rejected', code: 'INVALID_JSON' });
  }

  const action = parseAction(parsed);
  if (!action) {
    return json(400, { status: 'rejected', code: 'INVALID_REQUEST' });
  }

  const confirmationCode =
    action.action === 'accept-invite'
      ? 'INVITE_ACCEPTANCE_UNCONFIRMED'
      : action.action === 'confirm-password-reset'
        ? 'PASSWORD_RESET_UNCONFIRMED'
        : action.action === 'confirm-verification'
          ? 'EMAIL_VERIFICATION_UNCONFIRMED'
          : null;
  const confirmation = confirmationCode !== null;
  const unconfirmed = (
    status: 502 | 503,
    code: NonNullable<typeof confirmationCode>
  ) => json(status, { status: 'unconfirmed', code });
  const invalidAcknowledgement = () =>
    confirmation
      ? unconfirmed(502, confirmationCode)
      : json(502, { status: 'rejected', code: 'INVALID_AUTH_RESPONSE' });

  let upstream: Response;
  try {
    const upstreamHeaders = new Headers({
      'content-type': 'application/json',
      'x-tenant-slug': action.tenantSlug
    });
    for (const name of ['x-rustok-effective-locale', 'accept-language']) {
      const value = request.headers.get(name);
      if (value) upstreamHeaders.set(name, value);
    }
    upstream = await fetch(RUSTOK_API_BASE_URL + action.path, {
      method: 'POST',
      headers: upstreamHeaders,
      body: JSON.stringify(action.payload),
      cache: 'no-store',
      redirect: 'error',
      signal: AbortSignal.timeout(10_000)
    });
  } catch {
    return confirmation
      ? unconfirmed(503, confirmationCode)
      : json(503, { status: 'rejected', code: 'AUTH_SERVICE_UNAVAILABLE' });
  }

  // Public token confirmations are single-use writes. A lost acknowledgement does
  // not prove that the mutation failed, and an invalid receipt is not success.
  const interrupted = upstream.status === 408 || upstream.status === 499;
  if (
    confirmation &&
    upstream.status !== 200 &&
    (upstream.status < 400 || upstream.status >= 500 || interrupted)
  ) {
    return unconfirmed(
      upstream.status >= 500 || interrupted ? 503 : 502,
      confirmationCode
    );
  }

  if (upstream.status >= 400 && upstream.status <= 599) {
    return json(upstream.status, {
      status: 'rejected',
      code: confirmation ? 'TOKEN_REJECTED' : 'AUTH_REQUEST_REJECTED'
    });
  }

  if (upstream.status !== 200) return invalidAcknowledgement();

  let upstreamBody: unknown;
  try {
    upstreamBody = await upstream.json();
  } catch {
    return invalidAcknowledgement();
  }
  if (
    !upstreamBody ||
    typeof upstreamBody !== 'object' ||
    !('status' in upstreamBody) ||
    upstreamBody.status !== 'ok' ||
    (action.action === 'accept-invite' &&
      (!('email' in upstreamBody) ||
        typeof upstreamBody.email !== 'string' ||
        !upstreamBody.email.trim()))
  ) {
    return invalidAcknowledgement();
  }

  // An owner acknowledgement for a public operation cannot authorize
  // changing this browser's session cookies.
  return json(200, { status: 'ok' });
}
