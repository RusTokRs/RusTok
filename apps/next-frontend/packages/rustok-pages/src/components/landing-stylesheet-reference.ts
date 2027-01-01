/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */
import type { PublishedLanding, StorefrontSection } from "../api/page-query";

export const LANDING_STYLESHEET_QUERY = "rustok_landing_css";
export const LANDING_STYLESHEET_ROUTE = "/published-landing.css";
export const LANDING_STYLESHEET_PATH_HEADER = "x-rustok-landing-css-document-path";

export type LandingStylesheetSource =
  | { kind: "page"; slug: string }
  | { kind: "home" }
  | { kind: "section"; section: StorefrontSection }
  | { kind: "category" };

export interface LandingStylesheetRequest {
  source: LandingStylesheetSource;
  locale: string;
  artifactLocale: string;
  artifactHash: string;
}

const SECTIONS = new Set<string>(["SHOP", "BLOG", "FORUM", "FORUM_CATEGORY", "FORUM_TOPIC"]);
const HASH = /^[a-f0-9]{64}$/;
const LOCALE = /^[A-Za-z]{2,8}(?:-[A-Za-z0-9]{1,8})*$/;

function validLocale(locale: string): boolean {
  return locale.length <= 32 && LOCALE.test(locale);
}

function validSlug(slug: string): boolean {
  return slug.length > 0 && slug.length <= 256 && !/[\u0000-\u001f\u007f/\\]/.test(slug);
}

/** Only a local, normalized pathname may become the stylesheet's own URL. */
export function landingDocumentPath(pathname: string): string {
  if (!pathname.startsWith("/") || pathname.startsWith("//") || pathname.length > 2048 ||
      /[\u0000-\u001f\u007f\\?#]/.test(pathname)) {
    throw new Error("Invalid landing document path");
  }
  const path = new URL(pathname, "https://landing.invalid").pathname;
  if (path.startsWith("//") || path.length > 2048) throw new Error("Invalid landing document path");
  return path;
}

function validRequest(value: LandingStylesheetRequest): boolean {
  return HASH.test(value.artifactHash) &&
    validLocale(value.locale) && validLocale(value.artifactLocale) &&
    (value.source.kind !== "page" || validSlug(value.source.slug)) &&
    (value.source.kind !== "section" || SECTIONS.has(value.source.section));
}

/** Capture the exact published artifact selected by the original owner read. */
export function landingStylesheetDescriptor(
  source: LandingStylesheetSource,
  locale: string,
  landing: PublishedLanding,
): LandingStylesheetRequest | null {
  if (!landing.css.trim()) return null;
  const descriptor = { source, locale, artifactLocale: landing.locale, artifactHash: landing.artifactHash };
  if (!validRequest(descriptor)) throw new Error("Invalid published landing stylesheet identity");
  return descriptor;
}

/** Same pathname, different query: CSS URL resolution keeps the document base,
 * even for a query-only resource or a storefront alias. */
export function landingStylesheetHref(pathname: string, request: LandingStylesheetRequest): string {
  if (!validRequest(request)) throw new Error("Invalid landing stylesheet request");
  const query = new URLSearchParams({
    [LANDING_STYLESHEET_QUERY]: request.source.kind,
    locale: request.locale,
    artifact_locale: request.artifactLocale,
    artifact_hash: request.artifactHash,
  });
  if (request.source.kind === "page") query.set("slug", request.source.slug);
  if (request.source.kind === "section") query.set("section", request.source.section);
  return landingDocumentPath(pathname) + "?" + query.toString();
}

/** Reject missing, duplicate, unknown or inappropriate request fields. */
export function parseLandingStylesheetRequest(query: URLSearchParams): LandingStylesheetRequest | null {
  const kind = query.get(LANDING_STYLESHEET_QUERY);
  const locale = query.get("locale");
  const artifactLocale = query.get("artifact_locale");
  const artifactHash = query.get("artifact_hash");
  if (!locale || !artifactLocale || !artifactHash) return null;
  let source: LandingStylesheetSource;
  const allowed = new Set([LANDING_STYLESHEET_QUERY, "locale", "artifact_locale", "artifact_hash"]);
  if (kind === "page") {
    const slug = query.get("slug");
    if (!slug || !validSlug(slug)) return null;
    source = { kind, slug };
    allowed.add("slug");
  } else if (kind === "section") {
    const section = query.get("section");
    if (!section || !SECTIONS.has(section)) return null;
    source = { kind, section: section as StorefrontSection };
    allowed.add("section");
  } else if (kind === "home" || kind === "category") {
    source = { kind };
  } else return null;
  if ([...query.keys()].some((key) => !allowed.has(key)) ||
      [...allowed].some((key) => query.getAll(key).length !== 1)) return null;
  const parsed = { source, locale, artifactLocale, artifactHash };
  return validRequest(parsed) ? parsed : null;
}

/** A stale stylesheet left by RSC streaming cannot style another landing or
 * the same immutable artifact on a URL with a different CSS resource base. */
export function landingStylesheetScope(pathname: string, request: LandingStylesheetRequest): string {
  if (!validRequest(request)) throw new Error("Invalid landing stylesheet scope");
  return request.artifactHash + ":" + request.artifactLocale + ":" +
    encodeURIComponent(landingDocumentPath(pathname));
}
