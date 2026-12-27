export const RUSTOK_SESSION_COOKIE_NAME = 'rustok-session';
export const RUSTOK_ACCESS_COOKIE_NAME = 'rustok-access';
export const RUSTOK_SESSION_COOKIE_PATH = '/api';
export const RUSTOK_ACCESS_COOKIE_PATH = '/api/rustok';
export const RUSTOK_SESSION_REQUEST_HEADER = 'x-rustok-session-request';
export const RUSTOK_EXPECTED_SESSION_ID_HEADER = 'x-rustok-expected-session-id';
export const ADMIN_SESSION_STATE_HEADER = 'x-rustok-admin-session-state';
export const ADMIN_SESSION_SIGN_IN_REQUIRED = 'sign-in-required';
export const ADMIN_SESSION_CHANGED = 'session-changed';
export const ADMIN_SESSION_REPLACED_CODE = 'SESSION_REPLACED';
export type AdminSessionState =
  typeof ADMIN_SESSION_SIGN_IN_REQUIRED | typeof ADMIN_SESSION_CHANGED;
// Response-only evidence from the Next Admin GraphQL gateway, not the owner.
export const ADMIN_GRAPHQL_DISPATCH_HEADER = 'x-rustok-admin-graphql-dispatch';
export type AdminGraphqlDispatch = 'not-forwarded' | 'not-executed' | 'unknown';
// Rust HTTP authentication middleware sets this only before GraphQL executes.
export const RUSTOK_AUTH_ADMISSION_HEADER = 'x-rustok-auth-admission';
export const RUSTOK_DIRECT_SESSION_UNAVAILABLE = 'direct-session-unavailable';
// Constants for Auth.js's public credential error code, not owner error text.
export const ADMIN_CREDENTIAL_RATE_LIMITED = 'rate_limited';
export const ADMIN_CREDENTIAL_UNCONFIRMED = 'session_unconfirmed';
export const RUSTOK_ACCESS_REFRESH_SKEW_MS = 60_000;
const MAX_AUTH_JWT_BYTES = 16 * 1024;

const adminSessionEvents = new EventTarget();

/** Set only on a trusted gateway-generated response, never an upstream pass-through. */
export function markAdminSignInRequired(response: Response): Response {
  response.headers.set(
    ADMIN_SESSION_STATE_HEADER,
    ADMIN_SESSION_SIGN_IN_REQUIRED
  );
  return response;
}

/** The gateway is the authority for its own pre-dispatch admission result. */
export function markAdminSessionAdmissionFailure(
  response: Response,
  failure: { code: string; retryable: boolean }
): Response {
  if (failure.retryable !== false) return response;
  if (response.status === 401 && failure.code === 'UNAUTHORIZED') {
    return markAdminSignInRequired(response);
  }
  if (response.status === 409 && failure.code === ADMIN_SESSION_REPLACED_CODE) {
    response.headers.set(ADMIN_SESSION_STATE_HEADER, ADMIN_SESSION_CHANGED);
  }
  return response;
}

function readAdminSessionState(response: Response): AdminSessionState | null {
  if (response.redirected) return null;
  const state = response.headers.get(ADMIN_SESSION_STATE_HEADER);
  if (response.status === 401 && state === ADMIN_SESSION_SIGN_IN_REQUIRED)
    return state;
  if (response.status === 409 && state === ADMIN_SESSION_CHANGED) return state;
  return null;
}

export function isAdminSignInRequiredResponse(response: Response): boolean {
  return readAdminSessionState(response) === ADMIN_SESSION_SIGN_IN_REQUIRED;
}

/** Document-local UI notification only; it cannot grant or revoke authority. */
export function subscribeAdminSessionState(
  expectedSessionId: string,
  onState: (state: AdminSessionState) => void
): () => void {
  if (!isCanonicalSessionId(expectedSessionId)) return () => {};
  const listener = (event: Event) => {
    const { sessionId, state } = (
      event as CustomEvent<{
        sessionId: string;
        state: AdminSessionState;
      }>
    ).detail;
    if (sessionId === expectedSessionId) onState(state);
  };
  adminSessionEvents.addEventListener(ADMIN_SESSION_STATE_HEADER, listener);
  return () =>
    adminSessionEvents.removeEventListener(
      ADMIN_SESSION_STATE_HEADER,
      listener
    );
}

/** Call only for the fixed, same-origin admin gateway response. */
export function notifyAdminSessionState(
  response: Response,
  expectedSessionId: unknown
): void {
  if (typeof window === 'undefined' || !isCanonicalSessionId(expectedSessionId))
    return;
  const state = readAdminSessionState(response);
  if (state) {
    adminSessionEvents.dispatchEvent(
      new CustomEvent(ADMIN_SESSION_STATE_HEADER, {
        detail: { sessionId: expectedSessionId, state }
      })
    );
  }
}

/** Auth-owned HttpOnly envelope. The BFF relays both components unchanged. */
export interface RustokRefreshCredential {
  token: string;
  retrySeed: string;
}

function isSecret(value: string): boolean {
  return (
    value.length === 64 &&
    /^[0-9a-f]{64}$/.test(value) &&
    value !== '0'.repeat(64)
  );
}

export function encodeRustokRefreshCredential(
  credential: RustokRefreshCredential
): string {
  if (!isSecret(credential.token) || !isSecret(credential.retrySeed)) {
    throw new Error('Invalid refresh credential');
  }
  return credential.token + '.' + credential.retrySeed;
}

export function parseRustokRefreshCredential(
  value: string
): RustokRefreshCredential | null {
  if (value.length !== 129) return null;
  const parts = value.split('.');
  if (parts.length !== 2 || !isSecret(parts[0]) || !isSecret(parts[1]))
    return null;
  return { token: parts[0], retrySeed: parts[1] };
}

export interface RustokHostCookies {
  accessToken: string | null;
  refreshCredential: RustokRefreshCredential | null;
  invalid: boolean;
}

/** Inspect the raw Cookie header, not a framework map that may discard
 * duplicate names. Never select credentials by their order in the header.
 */
export function parseRustokHostCookies(
  header: string | null
): RustokHostCookies {
  const access: string[] = [];
  const refresh: string[] = [];
  for (const pair of (header ?? '').split(';')) {
    const separator = pair.indexOf('=');
    const name = (separator < 0 ? pair : pair.slice(0, separator)).trim();
    const value = separator < 0 ? '' : pair.slice(separator + 1).trim();
    if (name === RUSTOK_ACCESS_COOKIE_NAME) access.push(value);
    if (name === RUSTOK_SESSION_COOKIE_NAME) refresh.push(value);
  }
  const credential =
    refresh.length === 1 ? parseRustokRefreshCredential(refresh[0]) : null;
  const invalid =
    access.length > 1 ||
    refresh.length > 1 ||
    (refresh.length === 1 && credential === null) ||
    (access.length === 1 &&
      (!credential ||
        !access[0] ||
        access[0].length > MAX_AUTH_JWT_BYTES ||
        /[^\x21-\x7e]|,/.test(access[0])));
  return {
    accessToken: !invalid && access.length === 1 ? access[0] : null,
    refreshCredential: !invalid ? credential : null,
    invalid
  };
}

/** Only the exact same refresh attempt may be repeated, at most once. */
export async function retryAmbiguousRefresh<T>(
  attempt: () => Promise<T>,
  isAmbiguous: (error: unknown) => boolean
): Promise<T> {
  try {
    return await attempt();
  } catch (error) {
    if (!isAmbiguous(error)) throw error;
    return attempt();
  }
}

export interface ParsedRustokSessionCookie {
  credential: RustokRefreshCredential;
  expiresAtMs: number;
}

export function parseRustokSessionCookie(
  setCookies: readonly string[],
  receivedAtMs: number
): ParsedRustokSessionCookie | null {
  if (setCookies.length !== 1 || !Number.isSafeInteger(receivedAtMs))
    return null;

  const [pair, ...attributes] = setCookies[0].split(';');
  const separator = pair.indexOf('=');
  if (
    separator < 1 ||
    pair.slice(0, separator).trim() !== RUSTOK_SESSION_COOKIE_NAME
  ) {
    return null;
  }

  const value = pair.slice(separator + 1).trim();
  const credential = parseRustokRefreshCredential(value);
  if (!credential) return null;

  let deadline: string | undefined;
  for (const attribute of attributes) {
    const separator = attribute.indexOf('=');
    const name = (separator < 0 ? attribute : attribute.slice(0, separator))
      .trim()
      .toLowerCase();
    // A positive Max-Age would override Expires in a browser. It is not
    // permitted on an issuance receipt, even alongside a valid deadline.
    if (name === 'max-age') return null;
    if (name === 'expires') {
      if (separator < 0 || deadline !== undefined) return null;
      deadline = attribute.slice(separator + 1).trim();
    }
  }

  // Auth emits IMF-fixdate. Date.parse alone also accepts alternate formats
  // and normalizes impossible calendar dates instead of rejecting them.
  if (deadline === undefined || deadline.length !== 29) return null;
  const expiresAtMs = Date.parse(deadline);
  if (
    !Number.isSafeInteger(expiresAtMs) ||
    expiresAtMs <= receivedAtMs ||
    new Date(expiresAtMs).toUTCString() !== deadline
  ) {
    return null;
  }

  return { credential, expiresAtMs };
}

export function isCanonicalSessionId(value: unknown): value is string {
  return (
    typeof value === 'string' &&
    value.length === 36 &&
    /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(
      value
    ) &&
    value !== '00000000-0000-0000-0000-000000000000'
  );
}

/** Callers must obtain the actual lineage from the signed host session. */
export function isAdminSessionReplacement(
  expected: unknown,
  actual: unknown
): boolean {
  return (
    isCanonicalSessionId(expected) &&
    isCanonicalSessionId(actual) &&
    expected !== actual
  );
}

/** An explicitly bound browser intent must still belong to the current session.
 * Omitted headers preserve the existing BFF contract for unrelated callers.
 */
export function matchesExpectedRustokSession(
  expected: string | null,
  actual: unknown
): boolean {
  return (
    expected === null || (isCanonicalSessionId(expected) && expected === actual)
  );
}

function readRustokAccessClaims(
  accessToken: string
): Record<string, unknown> | null {
  if (accessToken.length > MAX_AUTH_JWT_BYTES) return null;
  try {
    const parts = accessToken.split('.');
    if (
      parts.length !== 3 ||
      parts.some((part) => !/^[A-Za-z0-9_-]+$/.test(part))
    )
      return null;
    const claims: unknown = JSON.parse(
      Buffer.from(parts[1], 'base64url').toString('utf8')
    );
    return claims !== null &&
      typeof claims === 'object' &&
      !Array.isArray(claims)
      ? (claims as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

/** Compare trusted response projections, not authenticate a JWT. The backend
 * remains the only authority for its signature, expiry and live session.
 */
export function rustokDirectSessionClaims(accessToken: string): {
  sessionId: string;
  userId: string;
  tenantId: string;
} | null {
  const claims = readRustokAccessClaims(accessToken);
  if (
    claims?.grant_type !== 'direct' ||
    !isCanonicalSessionId(claims.session_id) ||
    !isCanonicalSessionId(claims.sub) ||
    !isCanonicalSessionId(claims.tenant_id)
  )
    return null;
  return {
    sessionId: claims.session_id,
    userId: claims.sub,
    tenantId: claims.tenant_id
  };
}

export function matchesRustokDirectSession(
  token: string,
  sessionId: string,
  userId: string,
  tenantId: string | null | undefined
): boolean {
  const claims = rustokDirectSessionClaims(token);
  return (
    claims !== null &&
    claims.sessionId === sessionId &&
    claims.userId === userId &&
    claims.tenantId === tenantId
  );
}

/** The backend verifies the JWT. This only bounds the local access projection. */
export function rustokAccessTokenExpiryMs(accessToken: string): number | null {
  const expiry = readRustokAccessClaims(accessToken)?.exp;
  if (
    typeof expiry !== 'number' ||
    !Number.isSafeInteger(expiry) ||
    expiry <= 0
  ) {
    return null;
  }
  const expiryMs = expiry * 1000;
  return Number.isSafeInteger(expiryMs) &&
    Number.isFinite(new Date(expiryMs).getTime())
    ? expiryMs
    : null;
}

export function isRustokAccessTokenExpiring(
  accessToken: string,
  nowMs = Date.now()
): boolean {
  const expiry = rustokAccessTokenExpiryMs(accessToken);
  return expiry === null || expiry <= nowMs + RUSTOK_ACCESS_REFRESH_SKEW_MS;
}

/** Only a local dashboard route can be resumed after credentials sign-in. */
export function adminSignInDestination(value: string | null): string {
  const fallback = '/dashboard';
  if (
    !value ||
    !value.startsWith('/') ||
    value.startsWith('//') ||
    value.includes('\\')
  ) {
    return fallback;
  }
  if (
    Array.from(value).some((character) => {
      const code = character.charCodeAt(0);
      return code <= 32 || code === 127;
    })
  ) {
    return fallback;
  }

  const base = 'https://admin.invalid';
  try {
    const target = new URL(value, base);
    if (
      target.origin === base &&
      (target.pathname === fallback ||
        target.pathname.startsWith(fallback + '/'))
    ) {
      return target.pathname + target.search + target.hash;
    }
  } catch {
    // An invalid redirect is equivalent to an absent one.
  }
  return fallback;
}

/** Build the same local sign-in URL for the route guard and the open dashboard. */
export function adminSignInHref(destination: string): string {
  const query = new URLSearchParams({
    callbackUrl: adminSignInDestination(destination)
  });
  return '/auth/sign-in?' + query.toString();
}

export function isSameOriginRequest(
  requestUrl: string,
  origin: string | null,
  referer: string | null
): boolean {
  try {
    const expectedOrigin = new URL(requestUrl).origin;
    const source = origin ?? referer;
    return source !== null && new URL(source).origin === expectedOrigin;
  } catch {
    return false;
  }
}

/** The credentials-only host exposes a closed set of Auth.js actions.
 * Sign-out is host-owned, never forwarded to the generic Auth.js handler.
 */
export function authRouteAction(
  method: 'GET' | 'POST',
  segments: readonly string[]
): 'authjs' | 'logout' | 'reject' {
  const action = segments.join('/');
  // Compare segment counts too: an encoded slash is not a route alias.
  if (segments.length === 1 && action === 'signout') return 'logout';
  if (
    method === 'GET' &&
    segments.length === 1 &&
    ['session', 'csrf', 'providers', 'signin', 'error'].includes(action)
  )
    return 'authjs';
  if (method === 'POST' && segments.length === 1 && action === 'session')
    return 'authjs';
  if (
    method === 'POST' &&
    segments.length === 2 &&
    segments[0] === 'callback' &&
    segments[1] === 'credentials'
  )
    return 'authjs';
  return 'reject';
}

/** The credentials callback is the only publisher of an Auth.js identity.
 * Auth.js JWT session observations normally re-encode the cookie on every
 * read (including the proxy). An earlier read may arrive after confirmed
 * logout or a replacement login. Never let that read mutate the browser's
 * identity, including by deleting a newer identity on a stale invalid read.
 * Preserve independent response cookies and every other header unchanged.
 */
export function withoutAuthJsSessionCookieWrites(response: Response): Response {
  const headers = new Headers(response.headers);
  const cookies = headers.getSetCookie();
  const retained = cookies.filter((field) => {
    const separator = field.indexOf('=');
    const name = separator < 1 ? '' : field.slice(0, separator).trim();
    return !/^(?:__Secure-)?authjs\.session-token(?:\.\d+)?$/.test(name);
  });
  if (retained.length === cookies.length) return response;
  headers.delete('set-cookie');
  for (const field of retained) headers.append('set-cookie', field);
  return new Response(response.body, {
    status: response.status,
    statusText: response.statusText,
    headers
  });
}

interface LogoutIdentity {
  sessionId: string | null;
  tenantId: string | null;
  tenantSlug: string | null;
}

interface ConfirmedLogoutDependencies {
  readIdentity(): Promise<LogoutIdentity | null>;
  readCookies(): Promise<RustokHostCookies>;
  revoke(
    credential: RustokRefreshCredential,
    tenantSlug: string,
    sessionId: string,
    tenantId: string
  ): Promise<void>;
  prepareCookieCleanup(): Promise<readonly string[]>;
}

function logoutResponse(status: number, code: string): Response {
  return Response.json(
    status === 200 ? { status: 'ok' } : { status: 'rejected', code },
    { status, headers: { 'cache-control': 'no-store' } }
  );
}

/** CSRF admission is exact same-origin POST plus a canonical explicit
 * expected lineage header, not the generic Auth.js signout event.
 * Never clear cookies before a matching backend revocation is confirmed.
 */
export async function handleConfirmedLogout(
  request: Request,
  dependencies: ConfirmedLogoutDependencies
): Promise<Response> {
  if (request.method !== 'POST')
    return logoutResponse(405, 'METHOD_NOT_ALLOWED');
  if (request.headers.get('origin') !== new URL(request.url).origin) {
    return logoutResponse(403, 'FORBIDDEN');
  }
  const expected = request.headers.get(RUSTOK_EXPECTED_SESSION_ID_HEADER);
  if (!isCanonicalSessionId(expected))
    return logoutResponse(409, 'SESSION_LINEAGE_MISMATCH');

  try {
    const identity = await dependencies.readIdentity();
    if (isAdminSessionReplacement(expected, identity?.sessionId)) {
      return markAdminSessionAdmissionFailure(
        logoutResponse(409, ADMIN_SESSION_REPLACED_CODE),
        {
          code: ADMIN_SESSION_REPLACED_CODE,
          retryable: false
        }
      );
    }
    if (
      !identity ||
      identity.sessionId !== expected ||
      !identity.tenantSlug ||
      !isCanonicalSessionId(identity.tenantId)
    ) {
      return logoutResponse(409, 'SESSION_LINEAGE_MISMATCH');
    }
    const stored = await dependencies.readCookies();
    if (stored.invalid || !stored.refreshCredential) {
      return logoutResponse(409, 'SESSION_CREDENTIAL_UNAVAILABLE');
    }
    try {
      await dependencies.revoke(
        stored.refreshCredential,
        identity.tenantSlug,
        expected,
        identity.tenantId
      );
    } catch (error) {
      const status =
        error && typeof error === 'object' && 'status' in error
          ? error.status
          : null;
      if (status === 409 || status === 401 || status === 429) {
        return logoutResponse(status, 'SESSION_REVOCATION_REJECTED');
      }
      return logoutResponse(503, 'SESSION_REVOCATION_UNCONFIRMED');
    }
    // Stage all expirations before publishing any. A preparation failure
    // must leave the browser able to repeat its exact, owner-confirmed logout.
    const expirations = await dependencies.prepareCookieCleanup();
    if (expirations.length === 0) {
      throw new Error('Logout cookie cleanup was not prepared');
    }
    const response = logoutResponse(200, 'OK');
    for (const expiration of expirations) {
      response.headers.append('set-cookie', expiration);
    }
    return response;
  } catch {
    return logoutResponse(503, 'SESSION_LOGOUT_UNCONFIRMED');
  }
}

/** Browser transport: success requires the host's explicit confirmation,
 * not a redirect, an empty 2xx or Auth.js's client-side session projection.
 */
export async function requestConfirmedLogout(
  expectedSessionId: string | null | undefined,
  send: typeof fetch = fetch
): Promise<void> {
  if (!isCanonicalSessionId(expectedSessionId)) {
    throw new Error('Expected session identity is unavailable');
  }
  const response = await send('/api/auth/signout', {
    method: 'POST',
    credentials: 'same-origin',
    mode: 'same-origin',
    cache: 'no-store',
    redirect: 'error',
    headers: { [RUSTOK_EXPECTED_SESSION_ID_HEADER]: expectedSessionId },
    signal: AbortSignal.timeout(15_000)
  });
  if (response.status !== 200 || response.redirected) {
    notifyAdminSessionState(response, expectedSessionId);
    throw new Error('Sign-out could not be confirmed');
  }
  const body: unknown = await response.json();
  if (
    !body ||
    typeof body !== 'object' ||
    !('status' in body) ||
    body.status !== 'ok'
  ) {
    throw new Error('Sign-out could not be confirmed');
  }
}
