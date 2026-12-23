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
 * The published landing of one page locale: the sanitized body markup and the
 * stylesheet stored by the reviewed publish (`GqlPublishedLanding` on the
 * server). It is the only page content the storefront renders.
 */
export interface PublishedLanding {
  /** Locale the landing was published for; a fallback locale can differ from the requested one. */
  locale: string;
  /** Sanitized body markup. */
  html: string;
  /** Stylesheet of the landing, not yet scoped to a host element. */
  css: string;
  /** Identity of the artifact; changes whenever the markup or the stylesheet changes. */
  artifactHash: string;
}

export interface PageTranslation {
  locale: string;
  title: string | null;
  slug: string | null;
  metaTitle: string | null;
  metaDescription: string | null;
}

export interface PageDetail {
  id: string;
  version: number;
  status: string;
  effectiveLocale: string | null;
  translation: PageTranslation | null;
  /**
   * `null` when the page has no published landing for the effective locale on
   * the request channel.
   */
  landing: PublishedLanding | null;
}

/**
 * One read of a published page: its identity, SEO fields and published landing.
 *
 * The page `body` is deliberately absent. It is the Page Builder authoring
 * document, which the server returns only to callers that may save or publish
 * it and which is not sanitized for rendering.
 */
export const STOREFRONT_PAGE_QUERY = `
  query StorefrontPage($pageSlug: String!, $locale: String, $tenantId: UUID) {
    selectedPage: pageBySlug(slug: $pageSlug, locale: $locale, tenantId: $tenantId) {
      id
      version
      status
      effectiveLocale
      translation {
        locale
        title
        slug
        metaTitle
        metaDescription
      }
      landing {
        locale
        html
        css
        artifactHash
      }
    }
  }
`;

export interface StorefrontPageResponse {
  data?: { selectedPage: PageDetail | null };
  errors?: { message: string }[];
}

/**
 * Reads the response of {@link STOREFRONT_PAGE_QUERY}: the page, or `null` when
 * no published page matches the slug. Any GraphQL error fails the read, also
 * when partial data came with it: a page that lost its landing to an error must
 * not look like a page without a landing. Only an explicit null proves absence;
 * missing selection or malformed landing data is a failed read.
 */
export function readStorefrontPage(response: StorefrontPageResponse): PageDetail | null {
  if (response.errors?.length) {
    throw new Error(response.errors[0]?.message || "Page query failed");
  }
  const page = response.data?.selectedPage;
  if (page === null) {
    return null;
  }
  if (!page || !["draft", "published", "archived"].includes(page.status)) {
    throw new Error("Invalid page query response");
  }
  const { landing } = page;
  if (
    landing !== null &&
    (!landing ||
      typeof landing.locale !== "string" ||
      typeof landing.html !== "string" ||
      typeof landing.css !== "string" ||
      typeof landing.artifactHash !== "string")
  ) {
    throw new Error("Invalid published landing in page query response");
  }
  return page;
}

export interface PublishedHomePage {
  title: string | null;
  description: string | null;
  landing: PublishedLanding;
}

/** The assigned home is a public projection, never an authoring document. */
export const STOREFRONT_HOME_PAGE_QUERY = `
  query StorefrontHomePage($locale: String) {
    storefrontHomePage(locale: $locale) {
      title
      description
      landing { locale html css artifactHash }
    }
  }
`;

export function readStorefrontHomePage(response: {
  data?: { storefrontHomePage?: PublishedHomePage | null };
  errors?: { message: string }[];
}): PublishedHomePage | null {
  if (response.errors?.length) throw new Error("Published home query failed");
  const home = response.data?.storefrontHomePage;
  if (home === null) return null;
  if (!home ||
      (home.title !== null && typeof home.title !== "string") ||
      (home.description !== null && typeof home.description !== "string")) {
    throw new Error("Invalid published home response");
  }
  assertPublishedLanding(home.landing);
  return home;
}

function assertPublishedLanding(landing: PublishedLanding | null | undefined): asserts landing is PublishedLanding {
  if (!landing ||
      typeof landing.locale !== "string" || !landing.locale.trim() ||
      typeof landing.html !== "string" ||
      typeof landing.css !== "string" ||
      typeof landing.artifactHash !== "string" || !landing.artifactHash.trim()) {
    throw new Error("Invalid published landing");
  }
}

/** One tenant-level decorative artifact, not a lookup from category or buyer params. */
export const STOREFRONT_CATEGORY_LAYOUT_QUERY = `
  query StorefrontCategoryLayout($locale: String) {
    storefrontCategoryLayout(locale: $locale) { locale html css artifactHash }
  }
`;

export function readStorefrontCategoryLayout(response: {
  data?: { storefrontCategoryLayout?: PublishedLanding | null };
  errors?: { message: string }[];
}): PublishedLanding | null {
  if (response.errors?.length) throw new Error("Published category layout query failed");
  const landing = response.data?.storefrontCategoryLayout;
  if (landing === null) return null;
  assertPublishedLanding(landing);
  return landing;
}

export type StorefrontSection = "SHOP" | "BLOG" | "FORUM" | "FORUM_CATEGORY" | "FORUM_TOPIC";

export const STOREFRONT_SECTION_HOME_QUERY = `
  query StorefrontSectionHome($section: StorefrontSection!, $locale: String) {
    storefrontSectionHome(section: $section, locale: $locale) { locale html css artifactHash }
  }
`;

export function readStorefrontSectionHome(response: {
  data?: { storefrontSectionHome?: PublishedLanding | null };
  errors?: { message: string }[];
}): PublishedLanding | null {
  if (response.errors?.length) throw new Error("Published section home query failed");
  const landing = response.data?.storefrontSectionHome;
  if (landing === null) return null;
  assertPublishedLanding(landing);
  return landing;
}
