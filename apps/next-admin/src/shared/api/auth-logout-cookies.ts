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
  // Forward the exact expiration directives, not callback or CSRF cookies.
  const expirations = logout.headers.getSetCookie().filter((header) => {
    const parsed = new NextResponse(null, { headers: { 'set-cookie': header } })
      .cookies;
    return parsed
      .getAll()
      .some(
        ({ name, value, maxAge }) =>
          value === '' && maxAge === 0 && original.cookies.has(name)
      );
  });
  if (expirations.length === 0) {
    throw new Error('Auth.js did not expire the existing session cookies');
  }
  return expirations;
}
