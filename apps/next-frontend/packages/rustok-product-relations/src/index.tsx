/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { forLocale } from "@rustok/next-fluent/server";
import { RecommendationRails } from "./client";
import { normalizeRecommendationCurrency } from "./currency";
import { loadRecommendations } from "./recommendations";

export async function RelatedProductsSection({
  productId, locale, tenantSlug, routeCurrency,
}: {
  productId: string;
  locale: string;
  tenantSlug: string | null;
  routeCurrency?: string | string[];
}) {
  if (!tenantSlug) return null;
  const currencyCode = normalizeRecommendationCurrency(routeCurrency);
  let result;
  try {
    result = await loadRecommendations(tenantSlug, productId, locale, currencyCode);
  } catch {
    // This merchandising surface must not take down the Product buyer.
    return null;
  }
  if (!result.enabled) return null;
  const { recommendations } = result;
  if (!recommendations.related.length && !recommendations.accessories.length) return null;

  const product = await forLocale(locale, "Product");
  const catalog = await forLocale(locale, "Catalog");
  return (
    <RecommendationRails
      key={JSON.stringify([tenantSlug, productId, locale, currencyCode])}
      seed={recommendations}
      initialCurrency={currencyCode}
      tenantSlug={tenantSlug}
      productId={productId}
      locale={locale}
      titles={{
        related: product("relatedProducts"),
        accessories: product("productAccessories"),
      }}
      labels={{
        saleBadge: catalog("saleBadge"),
        bundleBadge: catalog("bundleBadge"),
        fromPrice: catalog("fromPrice"),
        unpriced: product("pricingUnpriced"),
      }}
    />
  );
}
