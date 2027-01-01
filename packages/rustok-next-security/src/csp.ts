/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

/**
 * Shared request-local nonce and document CSP contract for the Next hosts.
 * The host proxy issues one unpredictable nonce and puts the policy in the
 * renderer's request header. Host-owned inline script elements use that same
 * value. Enforcement/report-only rollout remains a host decision.
 * Framework-neutral: Web Crypto and Web Headers only.
 */
/** Request header carrying the nonce from the proxy to the renderer. */
export const CSP_NONCE_HEADER = "x-nonce";

/** Header carrying the policy that Next.js parses to nonce framework assets. */
export const CSP_POLICY_HEADER = "Content-Security-Policy";
export const CSP_REPORT_ONLY_HEADER = "Content-Security-Policy-Report-Only";

/** Never forward caller-provided nonce or policy capabilities. */
export function stripCspRequestHeaders(headers: Headers): void {
  headers.delete(CSP_NONCE_HEADER);
  headers.delete(CSP_POLICY_HEADER);
  headers.delete(CSP_REPORT_ONLY_HEADER);
}

/**
 * CSP3 `base64-value` characters, bounded so a malformed or attacker-supplied
 * header cannot inject a directive into `nonce-…` or an HTML attribute.
 */
const NONCE_PATTERN = /^(?=.{8,128}$)[A-Za-z0-9+/_-]+={0,2}$/;

/** One unpredictable, request-local nonce with 128 bits of Web Crypto entropy. */
export function createCspNonce(): string {
  const crypto = globalThis.crypto;
  if (!crypto?.getRandomValues) {
    throw new Error("Web Crypto getRandomValues is required to issue a CSP nonce");
  }

  const bytes = crypto.getRandomValues(new Uint8Array(16));
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return globalThis.btoa(binary);
}

export function isValidCspNonce(value: string | null | undefined): value is string {
  return typeof value === "string" && NONCE_PATTERN.test(value);
}

// Only destinations that cannot display an HTML document qualify. In
// particular, object and embed can display HTML and must remain protected.
const NON_DOCUMENT_FETCH_DESTINATIONS = new Set([
  "audio",
  "font",
  "image",
  "manifest",
  "script",
  "serviceworker",
  "sharedworker",
  "style",
  "track",
  "video",
  "worker",
]);

/**
 * Only an explicitly identified subresource may skip the document boundary.
 * HTML navigations and RSC requests take precedence over conflicting resource
 * hints. A dotted slug or an absent/ambiguous Accept header is not proof of a
 * static resource (the host can render HTML or an HTML 404 at that URL).
 */
export function hasDocumentCspIntent(headers: Pick<Headers, "get">): boolean {
  const destination = headers.get("sec-fetch-dest")?.toLowerCase();
  const accept = headers.get("accept")?.toLowerCase() ?? "";
  return (
    destination === "document" ||
    destination === "frame" ||
    destination === "iframe" ||
    destination === "object" ||
    destination === "embed" ||
    accept.includes("text/html") ||
    accept.includes("application/xhtml+xml") ||
    accept.includes("text/x-component") ||
    headers.get("rsc") !== null ||
    headers.get("next-router-state-tree") !== null
  );
}

export function shouldBypassCspForNonDocumentResource(
  headers: Pick<Headers, "get">,
): boolean {
  if (hasDocumentCspIntent(headers)) return false;
  const destination = headers.get("sec-fetch-dest")?.toLowerCase();
  return destination !== undefined && NON_DOCUMENT_FETCH_DESTINATIONS.has(destination);
}

export interface StrictCspOptions {
  nonce: string;
  /** Development needs `unsafe-eval` for React/Turbopack diagnostics; production does not. */
  isDev?: boolean;
  /** Storefront is same-origin only; Admin admits secure service connections. */
  host?: "storefront" | "admin";
}

/**
 * Builds a single-line, nonce-only policy. Style attributes are refused
 * outright (`style-src-attr 'none'`), so host-owned inline styles must be
 * nonce-bearing `<style>` elements instead of `style="…"` attributes.
 *
 * `frame-ancestors 'self'` keeps the same-origin rich-text frame usable while
 * refusing third-party embedding. `img-src`/`media-src` allow HTTPS assets
 * because published landings can reference media on an external CDN.
 */
export function buildStrictCsp({ nonce, isDev = false, host = "storefront" }: StrictCspOptions): string {
  if (!isValidCspNonce(nonce)) {
    throw new Error("invalid CSP nonce");
  }

  const scriptSources = ["'self'", `'nonce-${nonce}'`, "'strict-dynamic'"];
  if (isDev) scriptSources.push("'unsafe-eval'");
  const connections = host === "admin"
    ? ["'self'", "https:", "wss:", ...(isDev ? ["ws:"] : [])]
    : ["'self'"];

  return (
    [
      "default-src 'self'",
      `script-src ${scriptSources.join(" ")}`,
      "script-src-attr 'none'",
      `style-src 'self' 'nonce-${nonce}'`,
      "style-src-attr 'none'",
      "img-src 'self' data: blob: https:",
      "font-src 'self' data:",
      `connect-src ${connections.join(" ")}`,
      "media-src 'self' data: blob: https:",
      "frame-src 'self'",
      "object-src 'none'",
      "base-uri 'self'",
      "form-action 'self'",
      `frame-ancestors ${host === "admin" ? "'none'" : "'self'"}`,
    ].join("; ") + ";"
  );
}
