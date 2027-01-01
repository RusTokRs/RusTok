/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { storefrontGraphql } from "@/shared/lib/graphql.server";
import { getStorefrontTenantId, getStorefrontTenantSlug } from "@/shared/api/modules";
import type { GraphqlResponse } from "@/shared/lib/graphql";
import type { LandingStylesheetRequest } from "../components/landing-stylesheet-reference";

const FIELDS = "locale css artifactHash";
const PAGE = `query StorefrontPageStylesheet($pageSlug: String!, $locale: String!, $tenantId: UUID) {
  selectedPage: pageBySlug(slug: $pageSlug, locale: $locale, tenantId: $tenantId) {
    status
    landing { ${FIELDS} }
  }
}`;
const HOME = `query StorefrontHomeStylesheet($locale: String!) {
  storefrontHomePage(locale: $locale) { landing { ${FIELDS} } }
}`;
const SECTION = `query StorefrontSectionStylesheet($section: StorefrontSection!, $locale: String!) {
  storefrontSectionHome(section: $section, locale: $locale) { ${FIELDS} }
}`;
const CATEGORY = `query StorefrontCategoryStylesheet($locale: String!) {
  storefrontCategoryLayout(locale: $locale) { ${FIELDS} }
}`;

type StyleProjection = { locale: string; css: string; artifactHash: string };
type StyleResponse = {
  selectedPage?: { status: string; landing: StyleProjection | null } | null;
  storefrontHomePage?: { landing: StyleProjection } | null;
  storefrontSectionHome?: StyleProjection | null;
  storefrontCategoryLayout?: StyleProjection | null;
};

/** A narrow read of the same public Pages owner projection as the document.
 * Tenant/channel/locale admission stays in that query, not in URL parameters.
 * No Next cache, no draft access, no history lookup and no markup download. */
export async function readPublishedLandingStylesheet(request: LandingStylesheetRequest): Promise<string | null> {
  const { source, locale } = request;
  const tenant = getStorefrontTenantSlug() ?? undefined;
  let response: GraphqlResponse<StyleResponse>;
  let landing: StyleProjection | null | undefined;
  switch (source.kind) {
    case "page":
      response = await storefrontGraphql<StyleResponse>({
        query: PAGE, tenant,
        variables: { pageSlug: source.slug, locale, tenantId: getStorefrontTenantId() ?? undefined },
      });
      if (response.errors?.length) throw new Error("Published page stylesheet unavailable");
      if (response.data?.selectedPage === null) return null;
      if (!response.data?.selectedPage) throw new Error("Malformed page stylesheet projection");
      if (response.data.selectedPage.status !== "published") return null;
      landing = response.data.selectedPage.landing;
      break;
    case "home":
      response = await storefrontGraphql<StyleResponse>({ query: HOME, tenant, variables: { locale } });
      if (response.errors?.length) throw new Error("Published home stylesheet unavailable");
      if (response.data?.storefrontHomePage === null) return null;
      landing = response.data?.storefrontHomePage?.landing;
      break;
    case "section":
      response = await storefrontGraphql<StyleResponse>({
        query: SECTION, tenant, variables: { locale, section: source.section },
      });
      if (response.errors?.length) throw new Error("Published section stylesheet unavailable");
      landing = response.data?.storefrontSectionHome;
      break;
    case "category":
      response = await storefrontGraphql<StyleResponse>({ query: CATEGORY, tenant, variables: { locale } });
      if (response.errors?.length) throw new Error("Published category stylesheet unavailable");
      landing = response.data?.storefrontCategoryLayout;
      break;
  }
  if (landing === null) return null;
  if (!landing || typeof landing.css !== "string" ||
      typeof landing.locale !== "string" || typeof landing.artifactHash !== "string") {
    throw new Error("Invalid published stylesheet projection");
  }
  if (landing.artifactHash !== request.artifactHash || landing.locale !== request.artifactLocale) return null;
  return landing.css.trim() ? landing.css : null;
}
