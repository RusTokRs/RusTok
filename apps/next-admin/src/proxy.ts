// Next.js 16 Proxy entry point.
import { auth } from '@/auth';
import { adminDocumentCsp } from '@/shared/security/admin-csp';
import {
  adminSignInHref,
  withoutAuthJsSessionCookieWrites
} from '@/shared/api/auth-session';
import {
  EFFECTIVE_LOCALE_HEADER,
  LOCALE_COOKIE,
  resolveEffectiveLocale
} from '@/i18n/config';
import {
  NextResponse,
  type NextFetchEvent,
  type NextRequest
} from 'next/server';
const authenticatedProxy = auth((req, _event: NextFetchEvent) => {
  const { nextUrl, auth: session } = req;
  const sessionUser = session?.user;
  const hasSessionIdentity =
    typeof sessionUser?.id === 'string' && sessionUser.id.length > 0;
  const requiresEmailVerification =
    hasSessionIdentity && sessionUser?.emailVerificationRequired === true;
  const isAuthenticated =
    hasSessionIdentity && sessionUser?.emailVerificationRequired === false;
  const { headers: requestHeaders, policy } = adminDocumentCsp(
    nextUrl.pathname,
    req.headers,
    process.env.NODE_ENV === 'production',
    process.env.RUSTOK_STRICT_CSP === '1'
  );
  const locale = resolveEffectiveLocale({
    query: req.nextUrl.searchParams.get('locale'),
    cookie: req.cookies.get(LOCALE_COOKIE)?.value,
    effectiveHeader: req.headers.get(EFFECTIVE_LOCALE_HEADER),
    acceptLanguage: req.headers.get('accept-language')
  });
  requestHeaders.set(EFFECTIVE_LOCALE_HEADER, locale);
  // Server and client packages use next-fluent without per-page header options.
  requestHeaders.set('x-next-locale', locale);

  // Protected routes.
  const isDashboardRoute =
    nextUrl.pathname === '/dashboard' ||
    nextUrl.pathname.startsWith('/dashboard/');
  if (isDashboardRoute) {
    if (requiresEmailVerification) {
      return NextResponse.redirect(new URL('/verify-email', req.url));
    }
    if (!isAuthenticated) {
      return NextResponse.redirect(
        new URL(adminSignInHref(nextUrl.pathname + nextUrl.search), req.url)
      );
    }
  }

  // Root redirect.
  if (nextUrl.pathname === '/') {
    const destination = requiresEmailVerification
      ? '/verify-email'
      : isAuthenticated
        ? '/dashboard'
        : '/auth/sign-in';
    return NextResponse.redirect(new URL(destination, req.url));
  }

  const response = NextResponse.next({
    request: {
      headers: requestHeaders
    }
  });
  if (policy) {
    response.headers.set(policy.name, policy.value);
    response.headers.set('Cache-Control', 'private, no-store');
  }
  return response;
});

// The Auth.js wrapper appends its session cookies *after* the callback.
// Filter the final response, including redirects and pass-through responses.
export default async function proxy(
  request: NextRequest,
  event: NextFetchEvent
) {
  const response = await authenticatedProxy(request, event);
  return response instanceof Response
    ? withoutAuthJsSessionCookieWrites(response)
    : response;
}

export const config = {
  matcher: [
    '/',
    '/((?!_next(?:/|$)|_vercel(?:/|$)|favicon\\.ico$|api/auth(?:/|$)|richtext/frame(?:/|$)).*)'
  ]
};
