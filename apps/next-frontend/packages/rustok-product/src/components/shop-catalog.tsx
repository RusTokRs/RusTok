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
import { forLocale } from "@rustok/next-fluent/server";
import { parsePricingUuid } from "@rustok/pricing-frontend/core";
import Link from "@/shared/locale/shopper-navigation";
import { storefrontGraphql } from "@/shared/lib/graphql.server";
import { localizedPath } from "@/shared/seo/site";
import { Button } from "@/shared/ui/base/button";
import { fetchCatalogSearchOptions, fetchStorefrontProducts } from "../api/products";
import type { ProductCatalogCategoryOption, StorefrontProductListResponse } from "../api/types";
import { ProductGrid } from "./product-grid";

const SHOP_LIMIT = 8;
type ShopNewProductCount = 4 | 8 | 12;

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
    const name = typeof option.name === "string" ? option.name.trim() : "";
    const label = name || (typeof option.label === "string" ? option.label.trim() : "");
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

interface ShopCatalogProps {
  locale: string;
  tenantSlug: string | null;
  retryHref: string;
}

const loadShopCategories = cache((locale: string, tenantSlug: string | null) =>
  fetchCatalogSearchOptions(storefrontGraphql, locale, tenantSlug)
    .then((options) => rootCategoryEntrances(options.categoryOptions))
    .catch(() => null),
);
const loadShopProducts = cache((locale: string, tenantSlug: string | null, fetchLimit: ShopNewProductCount) =>
  fetchStorefrontProducts(storefrontGraphql, locale, {
    page: 1,
    perPage: fetchLimit,
    sortBy: "published_at",
    sortDirection: "desc",
  }, tenantSlug).catch(() => null),
);
const loadShopText = cache((locale: string) => forLocale(locale, "Catalog"));
type ShopText = Awaited<ReturnType<typeof loadShopText>>;

function CategoryEntrances({ categories, locale, t, retryHref }: {
  categories: ReturnType<typeof rootCategoryEntrances> | null;
  locale: string;
  t: ShopText;
  retryHref?: string;
}) {
  if (!categories) return (
    <div className="space-y-2">
      <p role="status" className="text-sm text-muted-foreground">{t("shopCategoriesUnavailable")}</p>
      {retryHref && <ShopRetry href={retryHref} label={t("shopRetry")} />}
    </div>
  );
  if (!categories.length) return null;
  const catalogHref = localizedPath(locale, "/products");
  return (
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
  );
}

function NewProducts({ list, locale, retryHref, t, count = SHOP_LIMIT }: {
  list: StorefrontProductListResponse | null;
  locale: string;
  retryHref: string;
  t: ShopText;
  count?: ShopNewProductCount;
}) {
  const cards = list
    ? Array.from(new Map(list.items.map((item) => [item.id, item])).values()).slice(0, count)
    : [];
  return (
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
  );
}

export async function ShopCatalogCategories({ locale, tenantSlug, retryHref }: ShopCatalogProps) {
  const [categories, t] = await Promise.all([loadShopCategories(locale, tenantSlug), loadShopText(locale)]);
  return <CategoryEntrances categories={categories} locale={locale} t={t} retryHref={retryHref} />;
}

export async function ShopCatalogNewProducts({
  locale, tenantSlug, retryHref, count = SHOP_LIMIT, fetchLimit = count,
}: ShopCatalogProps & { count?: ShopNewProductCount; fetchLimit?: ShopNewProductCount }) {
  const [list, t] = await Promise.all([loadShopProducts(locale, tenantSlug, fetchLimit), loadShopText(locale)]);
  return <NewProducts list={list} locale={locale} retryHref={retryHref} t={t} count={count} />;
}

/** The native Shop landing previews real channel-owned catalog data only. */
export async function ShopCatalog({ locale, tenantSlug, retryHref }: ShopCatalogProps) {
  const [categories, list, t] = await Promise.all([
    loadShopCategories(locale, tenantSlug),
    loadShopProducts(locale, tenantSlug, SHOP_LIMIT),
    loadShopText(locale),
  ]);
  return (
    <div className="space-y-8 border-t border-border pt-6">
      <CategoryEntrances categories={categories} locale={locale} t={t} retryHref={list ? retryHref : undefined} />
      <NewProducts list={list} locale={locale} retryHref={retryHref} t={t} />
    </div>
  );
}
