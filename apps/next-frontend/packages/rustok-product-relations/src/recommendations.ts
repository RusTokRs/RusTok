/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

"use server";

import type { StorefrontProductListPrice } from "@rustok/product-frontend";
import { fetchEnabledModules } from "@/shared/api/modules";
import { storefrontGraphql } from "@/shared/lib/graphql.server";

const RECOMMENDATIONS_QUERY = `
  query StorefrontProductRecommendations($productId: UUID!, $locale: String, $currencyCode: String) {
    storefrontProductRecommendations(productId: $productId, locale: $locale, currencyCode: $currencyCode) {
      related { ...RecommendationCard }
      accessories { ...RecommendationCard }
    }
  }
  fragment RecommendationCard on GqlStorefrontRelatedProduct {
    id
    title
    handle
    image { mediaId url altText position }
    priceFrom { currencyCode amount compareAtAmount onSale }
  }
`;

export type RelatedProduct = {
  id: string;
  title: string;
  handle: string;
  image: {
    mediaId: string;
    url: string;
    altText?: string | null;
    position: number;
  } | null;
  priceFrom: StorefrontProductListPrice | null;
};

export type Recommendations = { related: RelatedProduct[]; accessories: RelatedProduct[] };

export async function loadRecommendations(
  tenantSlug: string,
  productId: string,
  locale: string,
  currencyCode?: string,
): Promise<{ enabled: false } | { enabled: true; recommendations: Recommendations }> {
  const enabled = await fetchEnabledModules(tenantSlug);
  if (!enabled.includes("product") || !enabled.includes("product_relations")) {
    return { enabled: false };
  }
  const response = await storefrontGraphql<{ storefrontProductRecommendations?: Recommendations }>({
    query: RECOMMENDATIONS_QUERY,
    variables: { productId, locale, currencyCode },
    tenant: tenantSlug,
  });
  const recommendations = response.data?.storefrontProductRecommendations;
  if (response.errors?.length || !recommendations ||
      !Array.isArray(recommendations.related) || !Array.isArray(recommendations.accessories)) {
    throw new Error("Product recommendations are unavailable.");
  }
  return { enabled: true, recommendations };
}
