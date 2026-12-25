import 'server-only';

import { NextRequest, NextResponse } from 'next/server';

type AuthJsHandler = (request: NextRequest) => Promise<Response>;

/** Use Auth.js to stage its own cookie expirations without mutating the
 * ambient Next cookie store. The caller has already confirmed owner logout.
 */
export async function prepareAuthJsLogoutCookies(
  request: Request,
  handlers: { GET: AuthJsHandler; POST: AuthJsHandler }
): Promise<string[]> {
  const signIn = new URL('/auth/sign-in', request.url);
  const original = new NextRequest(new URL('/api/auth/csrf', request.url), {
    headers: { cookie: request.headers.get('cookie') ?? '' }
  });
  const csrf = await handlers.GET(original);
  if (csrf.status !== 200)
    throw new Error('Auth.js CSRF state was not available');
  const payload: unknown = await csrf.json();
  if (
    !payload ||
    typeof payload !== 'object' ||
    !('csrfToken' in payload) ||
    typeof payload.csrfToken !== 'string' ||
    !payload.csrfToken
  ) {
    throw new Error('Auth.js did not issue a CSRF token');
  }

  // Relay freshly issued Auth.js cookies only within this server-side call.
  // The browser never receives this transient CSRF state.
  const staged = new NextRequest(original.url, { headers: original.headers });
  const csrfCookies = new NextResponse(null, { headers: csrf.headers }).cookies;
  for (const { name, value } of csrfCookies.getAll()) {
    staged.cookies.set(name, value);
  }
  const logout = await handlers.POST(
    new NextRequest(new URL('/api/auth/signout', request.url), {
      method: 'POST',
      headers: {
        cookie: staged.headers.get('cookie') ?? '',
        'content-type': 'application/x-www-form-urlencoded'
      },
      body: new URLSearchParams({
        csrfToken: payload.csrfToken,
        callbackUrl: signIn.href
      })
    })
  );
  const target = logout.headers.get('location');
  if (
    logout.status !== 302 ||
    target === null ||
    new URL(target, request.url).href !== signIn.href
  ) {
    throw new Error('Auth.js sign-out was not confirmed');
  }

  // Auth.js owns session-cookie names, including chunked or secure cookies.
  // Next 16.4.6's ResponseCookies parser compacts falsy fields: an explicit
  // empty value and Max-Age=0 disappear from its projected cookie. Inspect
  // the owner's raw, separate Set-Cookie directives and forward them exactly.
  // Never manufacture an expiration from an unconfirmed cookie.
  const expirations: string[] = [];
  const expiredNames = new Set<string>();
  for (const header of logout.headers.getSetCookie()) {
    const [pair, ...attributes] = header.split(';');
    const separator = pair.indexOf('=');
    if (separator < 1) continue;
    const name = pair.slice(0, separator).trim();
    if (!original.cookies.has(name)) continue;
    const value = pair.slice(separator + 1).trim();

    const maxAges: string[] = [];
    for (const attribute of attributes) {
      const delimiter = attribute.indexOf('=');
      const key = (delimiter < 0 ? attribute : attribute.slice(0, delimiter))
        .trim()
        .toLowerCase();
      if (key === 'max-age')
        maxAges.push(
          delimiter < 0 ? '' : attribute.slice(delimiter + 1).trim()
        );
    }
    // A malformed/ambiguous deletion must fail the complete staging operation,
    // rather than publishing only a subset of the original session chunks.
    if (value !== '' && !maxAges.includes('0')) continue;
    if (
      value !== '' ||
      maxAges.length !== 1 ||
      maxAges[0] !== '0' ||
      expiredNames.has(name)
    ) {
      throw new Error('Auth.js issued an ambiguous cookie expiration');
    }
    expiredNames.add(name);
    expirations.push(header);
  }
  if (expirations.length === 0) {
    throw new Error('Auth.js did not expire the existing session cookies');
  }
  // SessionStore uses decimal suffixes for chunked cookies. Derive the
  // family from the owner's issued deletions rather than hardcoding its name.
  const families = new Set(
    [...expiredNames].map((name) => name.replace(/\.\d+$/, ''))
  );
  for (const { name } of original.cookies.getAll()) {
    const belongsToExpiredFamily = [...families].some(
      (family) =>
        name === family ||
        (name.startsWith(family + '.') &&
          /^\d+$/.test(name.slice(family.length + 1)))
    );
    if (belongsToExpiredFamily && !expiredNames.has(name)) {
      throw new Error('Auth.js did not expire every observed session chunk');
    }
  }
  return expirations;
}
