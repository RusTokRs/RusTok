/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { forLocale } from "@rustok/next-fluent/server";
import { parsePricingUuid } from "@rustok/pricing-frontend/core";
import { storefrontGraphql } from "@/shared/lib/graphql.server";
import { fetchStorefrontProducts } from "../api/products";
import type { StorefrontProductDetail, StorefrontProductListItem } from "../api/types";
import { ProductCard } from "./product-card";

async function loadSameBrandProducts(
  product: Pick<StorefrontProductDetail, "id" | "brands">,
  locale: string,
  tenantSlug: string | null,
): Promise<StorefrontProductListItem[]> {
  if (!Array.isArray(product.brands)) return [];
  const primary = product.brands.filter((brand) => brand?.isPrimary === true);
  if (primary.length !== 1) return [];

  const currentId = parsePricingUuid(product.id);
  const brandId = parsePricingUuid(primary[0].brandId);
  // The Brand-scoped public catalog admits the active Brand and current channel
  // before applying its exact ID. Display vendor is never an association.
  const catalog = await fetchStorefrontProducts(
    storefrontGraphql,
    locale,
    { page: 1, perPage: 9 },
    tenantSlug,
    brandId,
  );
  const seen = new Set([currentId]);
  const cards: StorefrontProductListItem[] = [];
  for (const item of catalog.items) {
    // GraphQL uses GqlProductStatus::Active; archived and unpublished rows
    // never become rail cards even if a projection is malformed.
    if (
      item?.status?.toLowerCase() !== "active" ||
      typeof item.publishedAt !== "string" ||
      !item.publishedAt.trim() ||
      typeof item.title !== "string" ||
      !item.title.trim() ||
      typeof item.handle !== "string"
    ) continue;
    let id: string;
    try {
      id = parsePricingUuid(item.id);
    } catch {
      continue;
    }
    if (seen.has(id)) continue;
    seen.add(id);
    cards.push(item);
    if (cards.length === 8) break;
  }
  return cards;
}

export async function SameBrandProductsSection({
  product,
  locale,
  tenantSlug,
}: {
  product: Pick<StorefrontProductDetail, "id" | "brands">;
  locale: string;
  tenantSlug: string | null;
}) {
  let cards: StorefrontProductListItem[];
  try {
    cards = await loadSameBrandProducts(product, locale, tenantSlug);
  } catch {
    // Optional merchandising must not block the primary Product or its buyer.
    return null;
  }
  if (cards.length === 0) return null;

  const t = await forLocale(locale, "Product");
  return (
    <aside
      data-product-same-brand=""
      aria-labelledby={`same-brand-${product.id}`}
      className="min-w-0 space-y-3 rounded-lg border border-border bg-card p-3 sm:p-4"
    >
      <h2 id={`same-brand-${product.id}`} className="text-base font-semibold text-foreground">
        {t("sameBrandProducts")}
      </h2>
      <ul role="list" className="grid list-none gap-2 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-1">
        {cards.map(({ id, title, handle, primaryImage }) => (
          <li key={id} className="min-w-0">
            <ProductCard product={{ id, title, handle, primaryImage }} locale={locale} showPrice={false} layout="rail" />
          </li>
        ))}
      </ul>
    </aside>
  );
}
