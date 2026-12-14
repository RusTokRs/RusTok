/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { forLocale } from "@rustok/next-fluent/server";
import { parsePricingUuid } from "@rustok/pricing-frontend/core";
import Link from "@/shared/locale/shopper-navigation";
import { storefrontGraphql } from "@/shared/lib/graphql.server";
import { localizedPath } from "@/shared/seo/site";
import { Button } from "@/shared/ui/base/button";
import { loadStorefrontCatalog } from "../api/products";
import type { ProductCatalogCategoryOption } from "../api/types";
import { ProductGrid } from "./product-grid";

const SHOP_LIMIT = 8;

function rootCategoryEntrances(options: ProductCatalogCategoryOption[]) {
  const seen = new Map<string, string | null>();
  for (const option of options) {
    if (!option || typeof option.value !== "string") continue;
    let id: string;
    try {
      id = parsePricingUuid(option.value);
    } catch {
      continue;
    }
    const label = option.name?.trim() || option.label?.trim();
    // Only structural roots from Product's admitted category options, not
    // guessed hierarchy or promoted descendants in the UI.
    seen.set(id, !seen.has(id) && option.parentId === null && label ? label : null);
  }
  return Array.from(seen, ([id, label]) => ({ id, label }))
    .filter(({ label }) => label !== null)
    .slice(0, SHOP_LIMIT);
}

function ShopRetry({ href, label }: { href: string; label: string }) {
  // A document navigation reloads the owner data even without JavaScript.
  return <Button variant="outline" size="sm" asChild><a href={href}>{label}</a></Button>;
}

export async function ShopOverviewUnavailable({ locale, retryHref }: { locale: string; retryHref: string }) {
  const t = await forLocale(locale, "Catalog");
  return (
    <div className="space-y-2 rounded-lg border border-border p-4">
      <p role="alert" className="text-sm">{t("shopPublicationUnavailable")}</p>
      <ShopRetry href={retryHref} label={t("shopRetry")} />
    </div>
  );
}

/** The native Shop landing previews real channel-owned catalog data only. */
export async function ShopCatalog({ locale, tenantSlug, retryHref }: {
  locale: string;
  tenantSlug: string | null;
  retryHref: string;
}) {
  const [{ products, searchOptions }, t] = await Promise.all([
    loadStorefrontCatalog(storefrontGraphql, locale, {
      page: 1,
      perPage: SHOP_LIMIT,
      sortBy: "published_at",
      sortDirection: "desc",
    }, tenantSlug),
    forLocale(locale, "Catalog"),
  ]);
  const categories = searchOptions.status === "fulfilled"
    ? rootCategoryEntrances(searchOptions.value.categoryOptions)
    : [];
  const list = products.status === "fulfilled" ? products.value : null;
  const cards = list
    ? Array.from(new Map(list.items.map((item) => [item.id, item])).values()).slice(0, SHOP_LIMIT)
    : [];
  const catalogHref = localizedPath(locale, "/products");

  return (
    <div className="space-y-8 border-t border-border pt-6">
      {categories.length > 0 && (
        <nav aria-labelledby="shop-category-entrances" className="space-y-3">
          <h2 id="shop-category-entrances" className="text-xl font-semibold">{t("shopBrowseCategories")}</h2>
          <ul className="grid list-none gap-2 sm:grid-cols-2 lg:grid-cols-4">
            {categories.map(({ id, label }) => (
              <li key={id} className="min-w-0">
                <Button asChild variant="outline" className="h-auto min-h-11 w-full justify-start whitespace-normal break-words text-start">
                  <Link href={catalogHref + "?" + new URLSearchParams({ category_id: id })}>{label}</Link>
                </Button>
              </li>
            ))}
          </ul>
        </nav>
      )}
      {searchOptions.status === "rejected" && (
        <div className="space-y-2">
          <p role="status" className="text-sm text-muted-foreground">{t("shopCategoriesUnavailable")}</p>
          {list && <ShopRetry href={retryHref} label={t("shopRetry")} />}
        </div>
      )}
      <section aria-labelledby="shop-new-products" className="space-y-3">
        <h2 id="shop-new-products" className="text-xl font-semibold">{t("recentlyPublished")}</h2>
        {!list ? (
          <div className="space-y-2 rounded-lg border border-border p-4">
            <p role="alert" className="text-sm">{t("unavailable")}</p>
            <ShopRetry href={retryHref} label={t("shopRetry")} />
          </div>
        ) : cards.length === 0 ? (
          <p className="rounded-lg border border-dashed border-border p-4 text-sm text-muted-foreground">{t("shopEmpty")}</p>
        ) : (
          <ProductGrid
            products={cards}
            total={list.total}
            currentPage={list.page}
            perPage={list.perPage}
            hasNext={list.hasNext}
            locale={locale}
            showFilters={false}
          />
        )}
      </section>
    </div>
  );
}
