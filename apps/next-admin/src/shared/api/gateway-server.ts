import 'server-only';

import { auth } from '@/auth';
import {
  persistRustokSessionCookies,
  readRustokSessionCookies,
  refreshRustokSession,
  RustokSessionError
} from './auth-server';
import {
  ADMIN_SESSION_REPLACED_CODE,
  RUSTOK_EXPECTED_SESSION_ID_HEADER,
  isAdminSessionReplacement,
  isCanonicalSessionId,
  isRustokAccessTokenExpiring,
  matchesExpectedRustokSession,
  matchesRustokDirectSession
} from './auth-session';

export const RUSTOK_API_BASE_URL = (
  process.env.RUSTOK_API_URL ??
  process.env.NEXT_PUBLIC_API_URL ??
  'http://127.0.0.1:5150'
).replace(/\/+$/, '');

type GatewayFailure = {
  code: string;
  message: string;
  status: number;
  retryable: boolean;
};

function rejectGatewaySession(
  code: string,
  message: string,
  status: number,
  retryable = false
): { error: GatewayFailure } {
  return { error: { code, message, status, retryable } };
}

export async function gatewaySessionHeaders(
  request: Request,
  { requireSession = false } = {}
): Promise<{ headers: Headers } | { error: GatewayFailure }> {
  const session = await auth();
  const requestedSessionId = request.headers.get(
    RUSTOK_EXPECTED_SESSION_ID_HEADER
  );
  if (requireSession && requestedSessionId === null) {
    return rejectGatewaySession(
      'SESSION_LINEAGE_MISMATCH',
      'Expected session identity is required.',
      409
    );
  }
  if (
    !matchesExpectedRustokSession(
      requestedSessionId,
      session?.user?.rustokSessionId
    )
  ) {
    if (
      isAdminSessionReplacement(
        requestedSessionId,
        session?.user?.rustokSessionId
      )
    ) {
      // A different signed Auth.js projection is evidence that this
      // document is stale, not that its previous owner session was revoked.
      return rejectGatewaySession(
        ADMIN_SESSION_REPLACED_CODE,
        'The browser session changed. Reload this page.',
        409
      );
    }
    return rejectGatewaySession(
      'SESSION_LINEAGE_MISMATCH',
      'Session identity does not match. Reopen the operation.',
      409
    );
  }
  const stored = await readRustokSessionCookies();
  if (stored.invalid) {
    return rejectGatewaySession(
      'UNAUTHORIZED',
      'Invalid Rustok session cookies. Sign in again.',
      401
    );
  }
  const upstreamHeaders = new Headers({
    'content-type': 'application/json'
  });

  if (session?.user) {
    const tenantSlug = session.user.tenantSlug;
    const tenantId = session.user.tenantId;
    const expectedSessionId = session.user.rustokSessionId;
    if (
      !isCanonicalSessionId(expectedSessionId) ||
      !isCanonicalSessionId(tenantId)
    ) {
      return rejectGatewaySession(
        'UNAUTHORIZED',
        'Session identity is unavailable. Sign in again.',
        401
      );
    }
    const requestedTenantSlug = request.headers.get('x-tenant-slug');
    const requestedTenantId = request.headers.get('x-tenant-id');

    if (
      !tenantSlug ||
      (requestedTenantSlug !== null && requestedTenantSlug !== tenantSlug)
    ) {
      return rejectGatewaySession(
        'FORBIDDEN',
        'Workspace does not match the authenticated session',
        403
      );
    }

    if (
      tenantId &&
      requestedTenantId !== null &&
      requestedTenantId !== tenantId
    ) {
      return rejectGatewaySession(
        'FORBIDDEN',
        'Tenant does not match the authenticated session',
        403
      );
    }

    if (!stored.accessToken && !stored.refreshCredential) {
      return rejectGatewaySession(
        'UNAUTHORIZED',
        'Rustok session is unavailable. Sign in again.',
        401
      );
    }

    let accessToken = stored.accessToken;
    if (
      accessToken &&
      !matchesRustokDirectSession(
        accessToken,
        expectedSessionId,
        session.user.id,
        tenantId
      )
    ) {
      return rejectGatewaySession(
        'SESSION_LINEAGE_MISMATCH',
        'Session identity does not match. Sign in again.',
        409
      );
    }
    if (!accessToken || isRustokAccessTokenExpiring(accessToken)) {
      if (!stored.refreshCredential) {
        return rejectGatewaySession(
          'UNAUTHORIZED',
          'Rustok session expired. Sign in again.',
          401
        );
      }

      try {
        const refreshed = await refreshRustokSession(
          stored.refreshCredential,
          tenantSlug,
          expectedSessionId,
          tenantId,
          request.headers
        );
        if (
          refreshed.user.id !== session.user.id ||
          !matchesRustokDirectSession(
            refreshed.accessToken,
            expectedSessionId,
            session.user.id,
            tenantId
          )
        ) {
          // Do not attach another subject's credential to this Auth.js identity.
          return rejectGatewaySession(
            'FORBIDDEN',
            'Session identity does not match',
            403
          );
        }
        await persistRustokSessionCookies(refreshed);
        accessToken = refreshed.accessToken;
      } catch (error) {
        if (error instanceof RustokSessionError && error.status === 409) {
          // Rotation conflict and expected-lineage conflict both require
          // explicit re-observation; never blindly replay a stale domain intent.
          return rejectGatewaySession(
            'SESSION_REFRESH_CONFLICT',
            'Session refresh conflicted. Recheck the signed-in session.',
            409
          );
        }
        if (error instanceof RustokSessionError && error.status === 401) {
          return rejectGatewaySession(
            'UNAUTHORIZED',
            'Rustok session could not be refreshed. Sign in again.',
            401
          );
        }

        if (
          error instanceof RustokSessionError &&
          error.outcome === 'rejected'
        ) {
          return rejectGatewaySession(
            error.status === 429 ? 'RATE_LIMITED' : 'SESSION_REFRESH_REJECTED',
            'Session refresh was rejected; the operation was not forwarded.',
            error.status,
            error.status === 429
          );
        }
        return rejectGatewaySession(
          'SERVICE_UNAVAILABLE',
          'Session could not be refreshed; the operation was not forwarded.',
          503,
          true
        );
      }
    }

    upstreamHeaders.set('authorization', 'Bearer ' + accessToken);
    upstreamHeaders.set('x-tenant-slug', tenantSlug);
    if (tenantId) upstreamHeaders.set('x-tenant-id', tenantId);
  } else {
    if (requireSession) {
      return rejectGatewaySession('UNAUTHORIZED', 'Sign in to continue.', 401);
    }
    if (stored.accessToken || stored.refreshCredential) {
      return rejectGatewaySession(
        'UNAUTHORIZED',
        'Application session is unavailable. Sign in again.',
        401
      );
    }

    const tenantSlug = request.headers.get('x-tenant-slug');
    if (tenantSlug) upstreamHeaders.set('x-tenant-slug', tenantSlug);
  }

  for (const name of ['x-rustok-effective-locale', 'accept-language']) {
    const value = request.headers.get(name);
    if (value) upstreamHeaders.set(name, value);
  }

  return { headers: upstreamHeaders };
}

export const MAX_BODY_BYTES = 1024 * 1024;

export async function readBoundedBody(
  request: Request
): Promise<string | null> {
  const bytes = await readBoundedBytes(request, MAX_BODY_BYTES);
  return bytes === null ? null : new TextDecoder().decode(bytes);
}

export async function readBoundedBytes(request: Request, limit: number) {
  const reader = request.body?.getReader();
  if (!reader) return new Uint8Array(0);

  const chunks: Uint8Array[] = [];
  let size = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      size += value.byteLength;
      if (size > limit) {
        await reader.cancel();
        return null;
      }
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }

  const bytes = new Uint8Array(size);
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return bytes;
}
