/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { forLocale } from "@rustok/next-fluent/server";
import { ProductCard, type StorefrontProductListPrice } from "@rustok/product-frontend";
import { fetchEnabledModules } from "@/shared/api/modules";
import { storefrontGraphql } from "@/shared/lib/graphql";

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

type RelatedProduct = {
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

type Recommendations = { related: RelatedProduct[]; accessories: RelatedProduct[] };

function RecommendationRail({ id, title, items, locale, currencyCode }: {
  id: string;
  title: string;
  items: RelatedProduct[];
  locale: string;
  currencyCode?: string | null;
}) {
  if (!Array.isArray(items) || items.length === 0) return null;
  return (
    <section aria-labelledby={id} className="space-y-4 border-t border-border pt-6">
      <h2 id={id} className="text-xl font-semibold text-foreground">{title}</h2>
      <ul className="grid list-none grid-cols-2 gap-3 sm:grid-cols-3 sm:gap-4 xl:grid-cols-4">
        {items.map(({ id, title, handle, image, priceFrom }) => {
          // This projection owns an effective quote, not a fallback to buyer
          // pricing or an advertised list amount in another currency.
          const price =
            currencyCode && priceFrom?.currencyCode === currencyCode &&
            typeof priceFrom.amount === "string" && priceFrom.amount.trim()
              ? priceFrom
              : null;
          return (
            <li key={id} className="min-w-0">
              <ProductCard
                product={{ id, title, handle, primaryImage: image, priceFrom: price }}
                locale={locale}
                currencyCode={currencyCode ?? undefined}
                showPrice={price !== null}
              />
            </li>
          );
        })}
      </ul>
    </section>
  );
}

export async function RelatedProductsSection({
  productId, locale, tenantSlug, routeCurrency,
}: {
  productId: string;
  locale: string;
  tenantSlug: string | null;
  routeCurrency?: string | string[];
}) {
  // Only a single, explicitly supplied route currency opts in to quotes.
  const normalized = typeof routeCurrency === "string"
    ? routeCurrency.trim().toUpperCase()
    : "";
  const currencyCode = /^[A-Z]{3}$/.test(normalized) ? normalized : undefined;
  let recommendations: Recommendations | undefined;
  try {
    const enabled = await fetchEnabledModules(tenantSlug);
    if (!enabled.includes("product") || !enabled.includes("product_relations")) {
      return null;
    }
    const result = await storefrontGraphql<{ storefrontProductRecommendations?: Recommendations }>({
      query: RECOMMENDATIONS_QUERY,
      variables: { productId, locale, currencyCode },
      tenant: tenantSlug ?? undefined,
    });
    if (result.errors?.length) return null;
    recommendations = result.data?.storefrontProductRecommendations;
  } catch {
    // This merchandising surface must not take down the Product buyer.
    return null;
  }
  if (!recommendations || (!recommendations.related?.length && !recommendations.accessories?.length)) {
    return null;
  }

  const t = await forLocale(locale, "Product");
  return (
    <div className="space-y-6">
      <RecommendationRail id="product-accessories-title" title={t("productAccessories")}
        items={recommendations.accessories} locale={locale} currencyCode={currencyCode} />
      <RecommendationRail id="related-products-title" title={t("relatedProducts")}
        items={recommendations.related} locale={locale} currencyCode={currencyCode} />
    </div>
  );
}
