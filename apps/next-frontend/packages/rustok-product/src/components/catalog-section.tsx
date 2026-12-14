/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import Link from "@/shared/locale/shopper-navigation";
import { ArrowRight, Sparkles } from "lucide-react";
import { forLocale } from "@rustok/next-fluent/server";
import { storefrontGraphql } from "@/shared/lib/graphql.server";
import { loadStorefrontCatalog } from "../api/products";
import { ProductGrid } from "./product-grid";

interface CatalogSectionProps {
  locale: string;
  tenantSlug?: string | null;
  searchParams?: Record<string, string | string[] | undefined>;
}

export async function CatalogSection({
  locale,
  tenantSlug,
  searchParams = {},
}: CatalogSectionProps) {
  const t = await forLocale(locale, "Catalog");
  const categoryId =
    typeof searchParams.category_id === "string"
      ? searchParams.category_id
      : undefined;

  const { products, searchOptions } = await loadStorefrontCatalog(
    storefrontGraphql,
    locale,
    { categoryId, page: 1, perPage: 8, sortBy: "published_at", sortDirection: "desc" },
    tenantSlug,
  );
  const categories = searchOptions.status === "fulfilled" ? searchOptions.value.categoryOptions : [];

  return (
    <section className="space-y-6">
      {/* Section Header */}
      <div className="flex flex-col sm:flex-row sm:items-end justify-between gap-4 border-b border-border pb-4">
        <div>
          <div className="flex items-center gap-2">
            <span className="inline-flex items-center gap-1 rounded-full bg-primary/10 px-2.5 py-0.5 text-xs font-semibold text-primary">
              <Sparkles className="h-3 w-3" />
              {t("title")}
            </span>
          </div>
          <h2 className="mt-2 text-2xl font-bold tracking-tight text-foreground sm:text-3xl">
            {t("recentlyPublished")}
          </h2>
          <p className="mt-1 text-xs sm:text-sm text-muted-foreground">
            {t("subtitle")}
          </p>
        </div>

        <Link
          href={`/${locale}/products`}
          className="inline-flex items-center gap-1 text-xs font-semibold text-primary hover:underline group"
        >
          {t("viewAll")}
          <ArrowRight className="h-3.5 w-3.5 transition-transform group-hover:translate-x-0.5" />
        </Link>
      </div>

      {/* Category Pills (if any) */}
      {categories.length > 0 && (
        <div className="flex items-center gap-2 overflow-x-auto pb-2 scrollbar-none">
          <Link
            href={`/${locale}`}
            className={`rounded-full px-3.5 py-1 text-xs font-medium transition ${
              !categoryId
                ? "bg-primary text-primary-foreground shadow-xs"
                : "border border-border bg-card text-muted-foreground hover:bg-accent hover:text-foreground"
            }`}
          >
            {t("allCategories")}
          </Link>
          {categories.map((cat) => (
            <Link
              key={cat.value}
              href={`/${locale}?category_id=${encodeURIComponent(cat.value)}`}
              className={`whitespace-nowrap rounded-full px-3.5 py-1 text-xs font-medium transition ${
                categoryId === cat.value
                  ? "bg-primary text-primary-foreground shadow-xs"
                  : "border border-border bg-card text-muted-foreground hover:bg-accent hover:text-foreground"
              }`}
            >
              {cat.label}
            </Link>
          ))}
        </div>
      )}

      {products.status === "rejected" ? (
        <p role="status" className="rounded-lg border border-border bg-card p-4 text-sm text-muted-foreground">
          {t("unavailable")}
        </p>
      ) : (
        <ProductGrid
          products={products.value.items}
          total={products.value.total}
          currentPage={1}
          perPage={8}
          hasNext={false}
          locale={locale}
          currentCategory={categoryId}
          showFilters={false}
        />
      )}
    </section>
  );
}
