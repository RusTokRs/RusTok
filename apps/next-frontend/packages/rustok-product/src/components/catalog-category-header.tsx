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
import { parsePricingUuid } from "@rustok/pricing-frontend/core";
import { localizedPath } from "@/shared/seo/site";
import { Button } from "@/shared/ui/base/button";
import type { ProductCatalogCategoryOption } from "../api/types";
import { storefrontCatalogContext } from "../catalog/pagination";

function categoryUuid(value: unknown): string | null {
  if (typeof value !== "string") return null;
  try {
    return parsePricingUuid(value);
  } catch {
    return null;
  }
}

type Category = { id: string; label: string; parentId: string | null };

export async function CatalogCategoryHeader({
  locale, categoryId, categoryOptions, currencyCode, decoration,
}: {
  locale: string;
  categoryId?: string;
  categoryOptions?: ProductCatalogCategoryOption[];
  currencyCode?: string;
  decoration?: ReactNode;
}) {
  const t = await forLocale(locale, "Catalog");
  const requested = categoryUuid(categoryId);
  const categories = new Map<string, Category | null>();
  if (requested) {
    for (const option of categoryOptions ?? []) {
      const id = categoryUuid(option?.value);
      if (!id) continue;
      const name = typeof option.name === "string" ? option.name.trim() : "";
      const label = name || (typeof option.label === "string" ? option.label.trim() : "");
      // Duplicate IDs and missing labels cannot establish a navigation target.
      categories.set(id, !label || categories.has(id)
        ? null
        : { id, label, parentId: categoryUuid(option.parentId) });
    }
  }
  const current = requested ? categories.get(requested) : null;
  const parent = current?.parentId && current.parentId !== current.id
    ? categories.get(current.parentId)
    : null;
  const children = current
    ? Array.from(categories.values()).filter((category): category is Category =>
        !!category && category.id !== current.id && category.id !== parent?.id &&
        category.parentId === current.id)
    : [];

  function href(id?: string) {
    // Category browsing starts a fresh result set. Currency is storefront context;
    // page, search, sort, other facets, and buyer state do not carry over.
    const params = storefrontCatalogContext({ currency: currencyCode });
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
                <Link href={href()} className="break-words hover:underline">{t("allCategories")}</Link>
              </li>
              {parent && (
                <li className="flex min-w-0 items-center gap-2">
                  <ChevronRight aria-hidden="true" className="size-3.5 shrink-0 rtl:rotate-180" />
                  <Link href={href(parent.id)} className="min-w-0 break-words hover:underline">{parent.label}</Link>
                </li>
              )}
            </ol>
          </nav>
        )}
        <h1 className="break-words text-3xl font-bold tracking-tight text-foreground sm:text-4xl">
          {current?.label ?? t("title")}
        </h1>
        {!current && <p className="max-w-2xl text-sm text-muted-foreground">{t("subtitle")}</p>}
        {children.length > 0 && (
          <nav aria-labelledby="catalog-child-categories" className="space-y-2 pt-2">
            <h2 id="catalog-child-categories" className="text-sm font-semibold text-foreground">
              {t("childCategories")}
            </h2>
            <ul className="grid min-w-0 list-none gap-2 sm:grid-cols-2 lg:grid-cols-3">
              {children.map((child) => (
                <li key={child.id} className="min-w-0">
                  <Button asChild variant="outline" className="h-auto min-h-11 w-full justify-start whitespace-normal break-words text-start">
                    <Link href={href(child.id)}>{child.label}</Link>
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
