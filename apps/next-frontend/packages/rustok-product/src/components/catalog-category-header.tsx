/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { ReactNode } from "react";
import Link from "@/shared/locale/shopper-navigation";
import { ChevronRight } from "lucide-react";
import { forLocale } from "@rustok/next-fluent/server";
import { localizedPath } from "@/shared/seo/site";
import { Button } from "@/shared/ui/base/button";
import type { ProductCatalogCategoryOption } from "../api/types";
import { storefrontCatalogContext, type CatalogViewMode } from "../catalog/pagination";
import { catalogCategoryNavigation } from "../catalog/shop-categories";

export async function CatalogCategoryHeader({
  locale, categoryId, view, brandSearch, tagId, brandId, minPrice, maxPrice, categoryOptions, currencyCode, decoration,
}: {
  locale: string;
  categoryId?: string;
  view?: CatalogViewMode;
  brandSearch?: string;
  tagId?: string;
  brandId?: string;
  minPrice?: string;
  maxPrice?: string;
  categoryOptions?: ProductCatalogCategoryOption[];
  currencyCode?: string;
  decoration?: ReactNode;
}) {
  const t = await forLocale(locale, "Catalog");
  const { current, ancestors, children, siblings } = catalogCategoryNavigation(categoryOptions ?? [], categoryId)
    ?? { current: null, ancestors: [], children: [], siblings: [] };

  const related = children.length ? children : siblings;
  const relatedTitleId = children.length ? "catalog-child-categories" : "catalog-sibling-categories";

  function href(id?: string) {
    // Category browsing starts a fresh result set. Currency and the exact tag carry over;
    // page, search, sort, other facets, and buyer state do not carry over.
    const params = storefrontCatalogContext({ currency: currencyCode, tag_id: tagId, brand_id: brandId, min_price: minPrice, max_price: maxPrice, view });
    if (brandSearch) params.set("brand_search", brandSearch);
    if (id) params.set("category_id", id);
    const query = params.toString();
    const path = localizedPath(locale, "/products");
    return query ? path + "?" + query : path;
  }

  return (
    <>
      <header className="space-y-3 border-b border-border pb-6">
        {current && (
          <nav aria-label={t("categoryNavigation")} className="text-sm text-muted-foreground">
            <ol className="flex min-w-0 list-none flex-wrap items-center gap-x-2 gap-y-1">
              <li className="min-w-0">
                <Link href={href()} prefetch={false} className="break-words hover:underline">{t("allCategories")}</Link>
              </li>
              {ancestors.map((ancestor) => (
                <li key={ancestor.id} className="flex min-w-0 items-center gap-2">
                  <ChevronRight aria-hidden="true" className="size-3.5 shrink-0 rtl:rotate-180" />
                  <Link href={href(ancestor.id)} prefetch={false} className="min-w-0 break-words hover:underline">{ancestor.label}</Link>
                </li>
              ))}
              <li className="flex min-w-0 items-center gap-2">
                <ChevronRight aria-hidden="true" className="size-3.5 shrink-0 rtl:rotate-180" />
                <span aria-current="page" className="min-w-0 break-words font-medium text-foreground">{current.label}</span>
              </li>
            </ol>
          </nav>
        )}
        <h1 className="break-words text-3xl font-bold tracking-tight text-foreground sm:text-4xl">
          {current?.label ?? t("title")}
        </h1>
        {!current && <p className="max-w-2xl text-sm text-muted-foreground">{t("subtitle")}</p>}
        {related.length > 0 && (
          <nav aria-labelledby={relatedTitleId} className="space-y-2 pt-2">
            <h2 id={relatedTitleId} className="text-sm font-semibold text-foreground">
              {t(children.length ? "childCategories" : "siblingCategories")}
            </h2>
            <ul className="grid min-w-0 list-none gap-2 sm:grid-cols-2 lg:grid-cols-3">
              {related.map((child) => (
                <li key={child.id} className="min-w-0">
                  <Button asChild variant="outline" className="h-auto min-h-11 w-full justify-start whitespace-normal break-words text-start">
                    <Link href={href(child.id)} prefetch={false}>{child.label}</Link>
                  </Button>
                </li>
              ))}
            </ul>
          </nav>
        )}
      </header>
      {current && decoration}
    </>
  );
}
