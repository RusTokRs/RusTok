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
  | 'confirm-password-reset';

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

  const passwordConfirmation = action.action === 'confirm-password-reset';
  const unconfirmedReset = (status: 502 | 503) =>
    json(status, { status: 'unconfirmed', code: 'PASSWORD_RESET_UNCONFIRMED' });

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
    return passwordConfirmation
      ? unconfirmedReset(503)
      : json(503, { status: 'rejected', code: 'AUTH_SERVICE_UNAVAILABLE' });
  }

  // Recovery is a single-use write. A lost or invalid acknowledgement does
  // not prove that it failed, and an accepted-but-incomplete reply is not success.
  if (
    passwordConfirmation &&
    upstream.status !== 200 &&
    (upstream.status < 400 || upstream.status >= 500 || upstream.status === 408)
  ) {
    return unconfirmedReset(
      upstream.status >= 500 || upstream.status === 408 ? 503 : 502
    );
  }

  if (!upstream.ok) {
    const status =
      upstream.status >= 400 && upstream.status <= 599 ? upstream.status : 502;
    return json(status, {
      status: 'rejected',
      code: action.action.startsWith('confirm-')
        ? 'TOKEN_REJECTED'
        : 'AUTH_REQUEST_REJECTED'
    });
  }

  let upstreamBody: unknown;
  try {
    upstreamBody = await upstream.json();
  } catch {
    return passwordConfirmation
      ? unconfirmedReset(502)
      : json(502, { status: 'rejected', code: 'INVALID_AUTH_RESPONSE' });
  }
  if (
    !upstreamBody ||
    typeof upstreamBody !== 'object' ||
    !('status' in upstreamBody) ||
    upstreamBody.status !== 'ok'
  ) {
    return passwordConfirmation
      ? unconfirmedReset(502)
      : json(502, { status: 'rejected', code: 'INVALID_AUTH_RESPONSE' });
  }

  // The owner invalidated sessions for the account named by the reset token.
  // Its public acknowledgement cannot authorize changes to browser cookies.
  return json(200, { status: 'ok' });
}
