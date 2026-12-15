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
import { ChevronRight, Package } from "lucide-react";
import Link from "@/shared/locale/shopper-navigation";
import { storefrontGraphql } from "@/shared/lib/graphql.server";
import { localizedPath } from "@/shared/seo/site";
import { Button } from "@/shared/ui/base/button";
import { fetchShopCategoryOptions, fetchStorefrontProducts } from "../api/products";
import type { StorefrontProductListResponse } from "../api/types";
import { newestPublishedCatalogHref, newestPublishedCatalogSort } from "../catalog/pagination";
import { buildShopCategoryCards, findShopCategoryLink, type ShopCategoryCard, type ShopCategoryLink } from "../catalog/shop-categories";
import { ProductGrid } from "./product-grid";

const SHOP_LIMIT = 8;
type ShopNewProductCount = 4 | 8 | 12;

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

const loadShopDirectory = cache((locale: string, tenantSlug: string | null) =>
  fetchShopCategoryOptions(storefrontGraphql, locale, tenantSlug),
);
const loadShopCategories = (locale: string, tenantSlug: string | null) =>
  loadShopDirectory(locale, tenantSlug)
    .then((categories) => buildShopCategoryCards(localizedPath(locale, "/products"), categories))
    .catch(() => null);
const loadArrivalCategory = (locale: string, tenantSlug: string | null, categoryId: string) =>
  loadShopDirectory(locale, tenantSlug)
    .then((categories) => findShopCategoryLink(localizedPath(locale, "/products"), categories, categoryId))
    .catch(() => null);
const loadShopProducts = cache((locale: string, tenantSlug: string | null, fetchLimit: ShopNewProductCount, categoryId: string | null) =>
  fetchStorefrontProducts(storefrontGraphql, locale, {
    page: 1,
    perPage: fetchLimit,
    categoryId: categoryId ?? undefined,
    ...newestPublishedCatalogSort,
  }, tenantSlug).catch(() => null),
);
const loadShopText = cache((locale: string) => forLocale(locale, "Catalog"));
type ShopText = Awaited<ReturnType<typeof loadShopText>>;

function CategoryEntrances({ categories, t, retryHref }: {
  categories: ShopCategoryCard[] | null;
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
  return (
    <nav aria-label={t("shopBrowseCategories")} className="space-y-3">
      <h2 className="text-lg font-semibold text-foreground">{t("shopBrowseCategories")}</h2>
      <ul className="grid grid-cols-1 list-none gap-3 sm:grid-cols-2 xl:grid-cols-4">
        {categories.map(({ root, imageUrl, children }) => (
          <li key={root.id} className="min-w-0">
            <article className="h-full rounded-lg border border-border bg-card p-3 text-card-foreground transition-colors hover:border-primary/50 focus-within:border-primary">
              <h3>
                <Link href={root.href} prefetch={false} className="flex min-h-11 items-center gap-3 rounded-md p-2 text-start text-sm font-semibold hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring">
                  <span className="inline-flex size-12 shrink-0 items-center justify-center overflow-hidden rounded-md bg-muted text-muted-foreground">
                    {imageUrl ? (
                      // Media owns the delivery URL (tenant CDN or public proxy).
                      // eslint-disable-next-line @next/next/no-img-element
                      <img src={imageUrl} alt="" loading="lazy" decoding="async" className="h-full w-full object-cover" />
                    ) : <Package size={20} aria-hidden="true" />}
                  </span>
                  <span className="min-w-0 flex-1 break-words">{root.label}</span>
                  <ChevronRight size={16} className="shrink-0 text-muted-foreground rtl:rotate-180" aria-hidden="true" />
                </Link>
              </h3>
              {children.length > 0 && (
                <ul className="mt-1 list-none border-t border-border pt-1">
                  {children.map((child) => (
                    <li key={child.id}>
                      <Link href={child.href} prefetch={false} className="block min-h-9 break-words rounded-sm px-2 py-2 text-sm text-muted-foreground hover:text-foreground hover:underline focus-visible:outline-2 focus-visible:outline-ring">
                        {child.label}
                      </Link>
                    </li>
                  ))}
                </ul>
              )}
            </article>
          </li>
        ))}
      </ul>
    </nav>
  );
}

function NewProducts({ list, locale, retryHref, t, count = SHOP_LIMIT, categoryId = null, categoryLink }: {
  list: StorefrontProductListResponse | null;
  locale: string;
  retryHref: string;
  t: ShopText;
  count?: ShopNewProductCount;
  categoryId?: string | null;
  categoryLink?: ShopCategoryLink | null;
}) {
  const cards = list
    ? Array.from(new Map(list.items.map((item) => [item.id, item])).values()).slice(0, count)
    : [];
  return (
    <section aria-labelledby="shop-new-products" className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 id="shop-new-products" className="text-xl font-semibold">{t("recentlyPublished")}</h2>
        <div className="flex flex-wrap items-center gap-2">
          {categoryLink && (
            <Button asChild variant="outline" size="sm" className="h-auto min-h-8 whitespace-normal text-start">
              <Link href={categoryLink.href} prefetch={false}>
                {t("shopOpenCategory", { category: categoryLink.label })}
              </Link>
            </Button>
          )}
          {cards.length > 0 && (
            <Button asChild variant="outline" size="sm">
              <Link href={newestPublishedCatalogHref(locale, categoryId)} prefetch={false}>
                {t("viewAll")}
                <ChevronRight aria-hidden="true" className="size-4 rtl:rotate-180" />
              </Link>
            </Button>
          )}
        </div>
      </div>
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
  return <CategoryEntrances categories={categories} t={t} retryHref={retryHref} />;
}

export async function ShopCatalogNewProducts({
  locale, tenantSlug, retryHref, count = SHOP_LIMIT, categoryId = null,
}: ShopCatalogProps & { count?: ShopNewProductCount; categoryId?: string | null }) {
  const [list, t, categoryLink] = await Promise.all([
    loadShopProducts(locale, tenantSlug, count, categoryId),
    loadShopText(locale),
    categoryId ? loadArrivalCategory(locale, tenantSlug, categoryId) : null,
  ]);
  return <NewProducts list={list} locale={locale} retryHref={retryHref} t={t} count={count} categoryId={categoryId} categoryLink={categoryLink} />;
}

/** The native Shop landing previews real channel-owned catalog data only. */
export async function ShopCatalog({ locale, tenantSlug, retryHref }: ShopCatalogProps) {
  const [categories, list, t] = await Promise.all([
    loadShopCategories(locale, tenantSlug),
    loadShopProducts(locale, tenantSlug, SHOP_LIMIT, null),
    loadShopText(locale),
  ]);
  return (
    <div className="space-y-8 border-t border-border pt-6">
      <CategoryEntrances categories={categories} t={t} retryHref={list ? retryHref : undefined} />
      <NewProducts list={list} locale={locale} retryHref={retryHref} t={t} />
    </div>
  );
}
