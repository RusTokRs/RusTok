/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { readPublishedLandingStylesheet } from "@rustok/pages-frontend/src/api/landing-stylesheet";
import { scopeLandingCss } from "@rustok/pages-frontend/src/components/css-scope";
import {
  LANDING_STYLESHEET_PATH_HEADER,
  landingDocumentPath,
  landingStylesheetScope,
  parseLandingStylesheetRequest,
} from "@rustok/pages-frontend/src/components/landing-stylesheet-reference";
import { locales } from "@/i18n-config";

const RESOURCE_HEADERS = {
  "Cache-Control": "private, no-store",
  "X-Content-Type-Options": "nosniff",
  "Cross-Origin-Resource-Policy": "same-origin",
};

function refusal(status: number): Response {
  return new Response(null, { status, headers: RESOURCE_HEADERS });
}

export async function GET(request: Request): Promise<Response> {
  // Only the admitted host proxy issues this header on a same-document-path
  // stylesheet rewrite. Browser-supplied copies are stripped at ingress.
  const documentPath = request.headers.get(LANDING_STYLESHEET_PATH_HEADER);
  if (!documentPath) return refusal(404);
  const descriptor = parseLandingStylesheetRequest(new URL(request.url).searchParams);
  if (!descriptor || !locales.some((locale) => locale === descriptor.locale)) return refusal(400);
  try {
    const path = landingDocumentPath(documentPath);
    const css = await readPublishedLandingStylesheet(descriptor);
    if (css === null) return refusal(404);
    const scope = landingStylesheetScope(path, descriptor);
    // scope contains a validated hash/locale and a URI-encoded pathname only.
    const scopedCss = scopeLandingCss(css, `.fly-page-container[data-fly-landing-scope="${scope}"]`);
    return new Response(scopedCss, {
      status: 200,
      headers: { ...RESOURCE_HEADERS, "Content-Type": "text/css; charset=utf-8" },
    });
  } catch {
    // Owner/transport errors are not absence and must never serve a stale or
    // foreign stylesheet. Do not leak backend details to a public request.
    return refusal(503);
  }
}
