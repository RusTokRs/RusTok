/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { forLocale } from "@rustok/next-fluent/server";
import { ProductCard } from "@rustok/product-frontend";
import { fetchEnabledModules } from "@/shared/api/modules";
import { storefrontGraphql } from "@/shared/lib/graphql";

const RELATED_PRODUCTS_QUERY = `
  query StorefrontRelatedProducts($productId: UUID!, $locale: String) {
    storefrontRelatedProducts(productId: $productId, locale: $locale) {
      id
      title
      handle
      image { mediaId url altText position }
    }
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
};

export async function RelatedProductsSection({
  productId, locale, tenantSlug, currencyCode,
}: {
  productId: string;
  locale: string;
  tenantSlug: string | null;
  currencyCode?: string | null;
}) {
  let related: RelatedProduct[] | undefined;
  try {
    const enabled = await fetchEnabledModules(tenantSlug);
    if (!enabled.includes("product") || !enabled.includes("product_relations")) {
      return null;
    }

    const result = await storefrontGraphql<{ storefrontRelatedProducts?: RelatedProduct[] }>({
      query: RELATED_PRODUCTS_QUERY,
      variables: { productId, locale },
      tenant: tenantSlug ?? undefined,
    });
    if (result.errors?.length) return null;
    related = result.data?.storefrontRelatedProducts;
  } catch {
    // This merchandising surface must not take down the Product buyer.
    return null;
  }
  if (!Array.isArray(related) || related.length === 0) return null;

  const t = await forLocale(locale, "Product");
  return (
    <section aria-labelledby="related-products-title" className="space-y-4 border-t border-border pt-6">
      <h2 id="related-products-title" className="text-xl font-semibold text-foreground">
        {t("relatedProducts")}
      </h2>
      <ul className="grid list-none grid-cols-2 gap-3 sm:grid-cols-3 sm:gap-4 xl:grid-cols-4">
        {related.map(({ id, title, handle, image }) => (
          <li key={id} className="min-w-0">
            <ProductCard
              product={{ id, title, handle, primaryImage: image }}
              locale={locale}
              currencyCode={currencyCode ?? undefined}
              showPrice={false}
            />
          </li>
        ))}
      </ul>
    </section>
  );
}
