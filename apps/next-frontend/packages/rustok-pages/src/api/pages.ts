/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { cache } from "react";
import { storefrontGraphql } from "@/shared/lib/graphql.server";
import {
  type PageDetail,
  type PageTranslation,
  type PublishedLanding,
  type PublishedHomePage,
  type StorefrontSection,
  STOREFRONT_SECTION_HOME_QUERY,
  readStorefrontSectionHome,
  STOREFRONT_HOME_PAGE_QUERY,
  STOREFRONT_CATEGORY_LAYOUT_QUERY,
  readStorefrontCategoryLayout,
  readStorefrontHomePage,
  STOREFRONT_PAGE_QUERY,
  readStorefrontPage,
} from "./page-query";

export type { PageDetail, PageTranslation, PublishedLanding, PublishedHomePage, StorefrontSection };

/**
 * Fetches a published page with its published landing in one request, so the
 * page and the markup that is rendered for it come from the same read.
 * Returns `null` when no published page matches the slug.
 */
export async function fetchPublishedPage(
  slug: string,
  locale?: string,
  tenantSlug?: string | null,
  tenantId?: string | null,
): Promise<PageDetail | null> {
  const response = await storefrontGraphql<
    { selectedPage: PageDetail | null },
    { pageSlug: string; locale?: string; tenantId?: string }
  >({
    query: STOREFRONT_PAGE_QUERY,
    variables: {
      pageSlug: slug,
      locale,
      tenantId: tenantId ?? undefined,
    },
    tenant: tenantSlug ?? undefined,
  });

  return readStorefrontPage(response);
}

/** Body and metadata use the same owner read for a locale and tenant in this request. */
export const fetchPublishedHomePage = cache(async (
  locale: string,
  tenantSlug: string | null,
): Promise<PublishedHomePage | null> => {
  const response = await storefrontGraphql<
    { storefrontHomePage?: PublishedHomePage | null },
    { locale: string }
  >({
    query: STOREFRONT_HOME_PAGE_QUERY,
    variables: { locale },
    tenant: tenantSlug ?? undefined,
  });
  return readStorefrontHomePage(response);
});

/** The decorative category publication is shared by the tenant's admitted category views. */
export const fetchPublishedCategoryLayout = cache(async (
  locale: string,
  tenantSlug: string,
): Promise<PublishedLanding | null> => {
  const response = await storefrontGraphql<
    { storefrontCategoryLayout?: PublishedLanding | null },
    { locale: string }
  >({
    query: STOREFRONT_CATEGORY_LAYOUT_QUERY,
    variables: { locale },
    tenant: tenantSlug,
  });
  return readStorefrontCategoryLayout(response);
});

export const fetchPublishedSectionHome = cache(async (
  section: StorefrontSection,
  locale: string,
  tenantSlug: string,
): Promise<PublishedLanding | null> => {
  const response = await storefrontGraphql<
    { storefrontSectionHome?: PublishedLanding | null },
    { section: StorefrontSection; locale: string }
  >({
    query: STOREFRONT_SECTION_HOME_QUERY,
    variables: { section, locale },
    tenant: tenantSlug,
  });
  return readStorefrontSectionHome(response);
});
