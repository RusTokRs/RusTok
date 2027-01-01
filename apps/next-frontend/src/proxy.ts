/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import {
  compileTrustedHosts,
  hostMatchesTrustedList,
  resolveAcceptLanguage,
} from "@rustok/next-fluent/utils";
import { createI18nMiddleware } from "@rustok/next-fluent/middleware";
import { NextResponse, type NextRequest } from "next/server";

import {
  STOREFRONT_LANGUAGE_QUERY,
  STOREFRONT_LOCALE_COOKIE,
  STOREFRONT_LOCALE_MODE_HEADER,
} from "./shared/locale/public-path";
import { readHiddenLocalePolicy } from "./shared/locale/request-policy";
import {
  resolveStorefrontWebBinding,
  storefrontTrustedHostNames,
  type StorefrontWebBinding,
} from "./shared/storefront/web-binding";
import { forwardStorefrontWebGraphql } from "./shared/storefront/web-graphql";
import { defaultLocale, locales } from "./i18n-config";
import {
  LANDING_STYLESHEET_QUERY,
  LANDING_STYLESHEET_ROUTE,
  LANDING_STYLESHEET_PATH_HEADER,
  landingDocumentPath,
} from "@rustok/pages-frontend/src/components/landing-stylesheet-reference";
import {
  CSP_NONCE_HEADER,
  CSP_POLICY_HEADER,
  buildStrictCsp,
  createCspNonce,
  shouldBypassCspForNonDocumentResource,
} from "./shared/security/csp";

type StorefrontLocaleRouting = {
  i18n: ReturnType<typeof createI18nMiddleware>;
  trusted: ReturnType<typeof compileTrustedHosts>;
};
type I18nRequest = Parameters<StorefrontLocaleRouting["i18n"]>[0];
let localeRouting: StorefrontLocaleRouting | null | undefined;

function getLocaleRouting(): StorefrontLocaleRouting | null {
  if (localeRouting !== undefined) return localeRouting;
  try {
    // Deployment hosts are runtime configuration, not a build-time dependency.
    const trustedHosts = storefrontTrustedHostNames();
    localeRouting = {
      trusted: compileTrustedHosts(trustedHosts),
      i18n: createI18nMiddleware({ locales, defaultLocale, trustedHosts }),
    };
  } catch {
    console.error(
      "[storefront] Configure valid RUSTOK_STOREFRONT_WEB_HOSTS, " +
      "RUSTOK_STOREFRONT_TRUSTED_HOSTS, or a public storefront URL.",
    );
    localeRouting = null;
  }
  return localeRouting;
}

/**
 * Projects the Next request onto the minimal request contract the i18n
 * middleware declares. It copies the headers (including the new nonce/CSP
 * headers) into the response request override, so the renderer receives them.
 */
function i18nRequest(request: NextRequest, headers: Headers): I18nRequest {
  return {
    url: request.url,
    nextUrl: {
      pathname: request.nextUrl.pathname,
      search: request.nextUrl.search,
      basePath: request.nextUrl.basePath,
    },
    cookies: {
      get: (name: string) => {
        const value = request.cookies.get(name)?.value;
        return value === undefined ? undefined : { value };
      },
    },
    headers,
  };
}

async function shopperResponse(request: NextRequest, headers: Headers, web: StorefrontWebBinding | null): Promise<NextResponse | null> {
  const policy = await readHiddenLocalePolicy(web);
  if (!policy) return null;
  const { pathname, searchParams } = request.nextUrl;
  if (!pathname.startsWith("/") || pathname.startsWith("//") || pathname.includes("\\")) return null;
  const [, first = ""] = pathname.split("/");
  const explicit = locales.find((locale) => locale === first);
  if (explicit && !policy.enabledLocales.includes(explicit)) {
    return new NextResponse(null, { status: 404 });
  }
  const shopper = policy.enabledLocales.find(
    (locale) => locale === request.cookies.get(STOREFRONT_LOCALE_COOKIE)?.value,
  );
  const selection = searchParams.getAll(STOREFRONT_LANGUAGE_QUERY);
  const choose = explicit && selection.length === 1 && selection[0] === "1";
  const destination = request.headers.get("sec-fetch-dest");
  const document = destination === "document" || (
    !destination && !request.headers.has("rsc") && !request.headers.has("next-router-state-tree") &&
    !request.headers.get("accept")?.includes("text/x-component")
  );
  function setPreference(response: NextResponse, locale: string) {
    if (shopper !== locale) {
      response.cookies.set(STOREFRONT_LOCALE_COOKIE, locale, {
        path: "/", sameSite: "lax", httpOnly: true, maxAge: 31_536_000,
        secure: request.nextUrl.protocol === "https:",
      });
    }
    return response;
  }
  if (explicit) {
    if (document && (choose || shopper)) {
      const clean = pathname.slice(explicit.length + 1) || "/";
      if (clean.startsWith("//")) return null;
      const target = request.nextUrl.clone();
      target.pathname = clean;
      if (choose) target.searchParams.delete(STOREFRONT_LANGUAGE_QUERY);
      return setPreference(NextResponse.redirect(target, 307), explicit);
    }
    // Explicit language documents without a shopper cookie remain crawlable.
    // Prefixed RSC internal requests are already resolved; do not loop them.
    headers.set("x-next-locale", explicit);
    headers.set(STOREFRONT_LOCALE_MODE_HEADER, shopper ? "shopper" : "explicit");
    return NextResponse.next({ request: { headers } });
  }

  const priorLocale = policy.enabledLocales.find(
    (locale) => locale === request.cookies.get("NEXT_LOCALE")?.value,
  );
  const locale = shopper ?? priorLocale ??
    resolveAcceptLanguage(request.headers.get("accept-language"), policy.enabledLocales, policy.defaultLocale) ??
    policy.defaultLocale;
  const target = request.nextUrl.clone();
  target.pathname = "/" + locale + (pathname === "/" ? "" : pathname);
  headers.set("x-next-locale", locale);
  headers.set(STOREFRONT_LOCALE_MODE_HEADER, "shopper");
  const response = NextResponse.rewrite(target, { request: { headers } });
  return document ? setPreference(response, locale) : response;
}

/**
 * Strict CSP is enforced for every production HTML response. Development can
 * opt in with `RUSTOK_STRICT_CSP=1`; otherwise the nonce header is still
 * forwarded so host-owned inline elements render identically without an
 * enforcing policy that would fight Turbopack's development runtime.
 */
function strictCspEnabled(): boolean {
  return (
    process.env.NODE_ENV === "production" ||
    process.env.RUSTOK_STRICT_CSP === "1"
  );
}

export async function proxy(request: NextRequest): Promise<Response> {
  const routing = getLocaleRouting();
  if (!routing) {
    return new NextResponse(null, { status: 503, headers: { "Cache-Control": "private, no-store" } });
  }
  const host = request.headers.get("host");
  if (routing.trusted && (!host || !hostMatchesTrustedList(host, request.nextUrl.protocol, routing.trusted))) {
    return new NextResponse(null, { status: 421, headers: { "Cache-Control": "private, no-store" } });
  }
  const requestHeaders = new Headers(request.headers);
  // This request-only capability is issued by the proxy, never by a caller.
  requestHeaders.delete(STOREFRONT_LOCALE_MODE_HEADER);
  // CSP request headers are host capabilities too. Strip incoming values in
  // every branch, including API/resource bypasses and non-strict development.
  requestHeaders.delete(CSP_NONCE_HEADER);
  requestHeaders.delete(CSP_POLICY_HEADER);
  requestHeaders.delete(LANDING_STYLESHEET_PATH_HEADER);
  const path = request.nextUrl.pathname;
  let web: StorefrontWebBinding | null;
  try {
    web = resolveStorefrontWebBinding(host);
  } catch {
    return new NextResponse(null, { status: 421, headers: { "Cache-Control": "private, no-store" } });
  }
  if (path === "/api" || path.startsWith("/api/")) {
    // The backend may explicitly trust Next's peer IP. Never relay browser
    // forwarding claims through an external rewrite on any API route.
    for (const header of [
      "forwarded", "x-forwarded-host", "x-forwarded-for", "x-forwarded-proto",
      "x-forwarded-port", "x-real-ip", "x-rustok-required-web-host",
    ]) requestHeaders.delete(header);
    if (path !== "/api/graphql" || !web || request.method !== "POST") {
      return NextResponse.next({ request: { headers: requestHeaders } });
    }
    // A rewrite can replace the admitted storefront host with Next's own
    // listening hostname. Preserve the original request and verified binding.
    return forwardStorefrontWebGraphql(request, web);
  }
  // The browser sees the requested document pathname as the CSS URL, so
  // document-relative resources keep their exact base across aliases. This
  // internal rewrite is restricted to an actual stylesheet request and runs
  // after host admission, before locale redirects and subresource bypass.
  if (path === LANDING_STYLESHEET_ROUTE) {
    return new NextResponse(null, { status: 404, headers: { "Cache-Control": "private, no-store" } });
  }
  if (request.nextUrl.searchParams.has(LANDING_STYLESHEET_QUERY)) {
    if ((request.method !== "GET" && request.method !== "HEAD") ||
        request.headers.get("sec-fetch-dest") !== "style" ||
        !shouldBypassCspForNonDocumentResource(request.headers)) {
      return new NextResponse(null, { status: 404, headers: { "Cache-Control": "private, no-store" } });
    }
    try {
      requestHeaders.set(LANDING_STYLESHEET_PATH_HEADER, landingDocumentPath(path));
    } catch {
      return new NextResponse(null, { status: 400, headers: { "Cache-Control": "private, no-store" } });
    }
    const target = new URL(LANDING_STYLESHEET_ROUTE, request.url);
    target.search = request.nextUrl.search;
    return NextResponse.rewrite(target, { request: { headers: requestHeaders } });
  }
  if (shouldBypassCspForNonDocumentResource(request.headers)) {
    return NextResponse.next({ request: { headers: requestHeaders } });
  }

  const nonce = createCspNonce();
  const csp = strictCspEnabled()
    ? buildStrictCsp({ nonce, isDev: process.env.NODE_ENV !== "production" })
    : null;

  requestHeaders.set(CSP_NONCE_HEADER, nonce);
  // Next.js parses this request header to nonce framework scripts and
  // framework-owned inline styles with the same value.
  if (csp) requestHeaders.set(CSP_POLICY_HEADER, csp);

  const isRootResource =
    ["/robots.txt", "/sitemap.xml", "/favicon.ico"].includes(path) ||
    path === "/richtext" || path.startsWith("/richtext/");
  const shopper = isRootResource ? null : await shopperResponse(request, requestHeaders, web);
  const response = isRootResource
    ? NextResponse.next({ request: { headers: requestHeaders } })
    : shopper ?? await routing.i18n(i18nRequest(request, requestHeaders));
  if (shopper) response.headers.set("Cache-Control", "private, no-store");
  if (csp) {
    response.headers.set(CSP_POLICY_HEADER, csp);
    // A nonce is one-use: a cached HTML document would replay it to a
    // different request and defeat the policy.
    response.headers.set("Cache-Control", "private, no-store");
  }
  return response;
}

export const config = {
  // Do not exclude every dotted pathname: dynamic slugs and HTML 404s still
  // need the document policy. Only explicit subresource fetch destinations
  // may bypass it, and document/RSC signals take precedence.
  matcher: ["/", "/api/:path*", "/((?!api(?:/|$)|_next(?:/|$)|_vercel(?:/|$)).*)"],
};
