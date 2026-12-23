export const ADMIN_TOKEN_KEY = "rustok-admin-token";
export const ADMIN_TENANT_KEY = "rustok-admin-tenant";
export const ADMIN_USER_KEY = "rustok-admin-user";

export type AuthUser = {
  id: string;
  email: string;
  name?: string | null;
  role: string;
  /**
   * Effective RBAC permission snapshot (`"{resource}:{action}"` strings,
   * e.g. `pages:update`) as resolved by the backend auth service.
   * Capability decisions must read this list; `role` is for display only.
   */
  permissions?: string[];
};

export type AuthSession = {
  token: string;
  tenant: string;
  expiresAt?: number;
  invalid?: boolean;
};

const REFRESH_SAFETY_WINDOW_SECS = 60;

export function secsUntilExpiry(expiresAt: number, nowSecs = Math.floor(Date.now() / 1000)): number {
  return Math.max(0, expiresAt - nowSecs);
}

export function isSessionExpired(expiresAt: number, nowSecs = Math.floor(Date.now() / 1000)): boolean {
  return nowSecs >= expiresAt - REFRESH_SAFETY_WINDOW_SECS;
}

export type AuthError =
  | { type: "unauthorized" }
  | { type: "invalid_credentials" }
  | { type: "network" }
  | { type: "http"; status: number };

export function mapAuthError(status: number, isLogin: boolean): AuthError {
  if (status === 401 && isLogin) {
    return { type: "invalid_credentials" };
  }
  if (status === 401) {
    return { type: "unauthorized" };
  }
  return { type: "http", status };
}

// The Auth owner caps complete access JWTs at 16 KiB. Browser cookies are
// normally smaller; bound legacy observations before forwarding or decoding.
export const MAX_AUTH_JWT_BYTES = 16 * 1024;

function readCookie(name: string, source: string): { value: string; invalid: boolean } {
  const values: string[] = [];
  for (const pair of source.split(";")) {
    const separator = pair.indexOf("=");
    const key = (separator < 0 ? pair : pair.slice(0, separator)).trim();
    if (key !== name) continue;
    if (separator < 0) return { value: "", invalid: true };
    values.push(pair.slice(separator + 1).trim());
    if (values.length > 1) return { value: "", invalid: true };
  }
  if (!values.length) return { value: "", invalid: false };
  try {
    return { value: decodeURIComponent(values[0]), invalid: false };
  } catch {
    return { value: "", invalid: true };
  }
}

export function getCookieValue(name: string, cookieSource?: string) {
  const cookie = readCookie(name, cookieSource ?? document.cookie);
  return cookie.invalid || !cookie.value ? undefined : cookie.value;
}

function validTenant(value: string): boolean {
  return value.length > 0 && value.length <= 253 && /^[A-Za-z0-9_-]+$/.test(value);
}

export function getClientAuth(cookieSource?: string): AuthSession {
  // Read one immutable cookie snapshot, never select a duplicate by order.
  const source = cookieSource ?? document.cookie;
  const token = readCookie(ADMIN_TOKEN_KEY, source);
  const tenant = readCookie(ADMIN_TENANT_KEY, source);
  if (
    token.invalid || tenant.invalid ||
    token.value.length > MAX_AUTH_JWT_BYTES ||
    /[^\x21-\x7e]|,/.test(token.value) ||
    (tenant.value !== "" && !validTenant(tenant.value)) ||
    (token.value !== "" && tenant.value === "")
  ) {
    return { token: "", tenant: "", invalid: true };
  }
  return { token: token.value, tenant: tenant.value };
}

/** The browser cookie is only a projection; the host supplies the tenant. */
export function admitStorefrontSession(session: AuthSession | null, tenantSlug: string | null): boolean {
  if (!session || session.invalid || !tenantSlug || !validTenant(tenantSlug)) return false;
  return (!session.tenant || session.tenant === tenantSlug) &&
    (!session.token || session.tenant === tenantSlug);
}

/** Guest and refused observations both carry no bearer to the backend. */
export function storefrontAccessToken(cookieSource: string, tenantSlug: string | null): string | undefined {
  const session = getClientAuth(cookieSource);
  return admitStorefrontSession(session, tenantSlug) ? session.token || undefined : undefined;
}
