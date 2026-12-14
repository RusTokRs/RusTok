/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

"use client";

import { useTransition } from "react";
import { useTranslations } from "@rustok/next-fluent/client";
import { Input, NativeSelect } from "@rustok/ui-controls";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import {
  ListFilter,
  RotateCcw,
  Search,
} from "lucide-react";
import type {
  ProductCatalogFacet,
  ProductCatalogSearchOption,
} from "../api/types";
import {
  buildCatalogFacetFiltersView,
  buildCatalogFacetLabels,
} from "../catalog/facets";
import { resetCatalogFilters } from "../catalog/pagination";

interface ProductFiltersProps {
  categoryOptions: ProductCatalogSearchOption[];
  locale: string;
  currentSearch?: string;
  currentCategory?: string;
  currentSortBy?: string;
  currentSortDirection?: string;
  currentAttributeFilters?: string[];
  facets?: ProductCatalogFacet[];
  currencyCode?: string;
}

export function ProductFilters({
  categoryOptions,
  locale,
  currentSearch = "",
  currentCategory = "",
  currentSortBy = "published_at",
  currentSortDirection = "desc",
  currentAttributeFilters = [],
  facets = [],
  currencyCode,
}: ProductFiltersProps) {
  const router = useRouter();
  const searchParams = useSearchParams();
  const [isPending, startTransition] = useTransition();
  const t = useTranslations("Catalog");

  // The panel is a pure view over the owner's counts and the current route state: every bucket is
  // a link that toggles one `code=value` selection, so deep links stay shareable and the component
  // keeps no client-side filter state.
  const facetPanel = buildCatalogFacetFiltersView(
    `/${locale}/products`,
    facets,
    {
      search: currentSearch,
      categoryId: currentCategory,
      sortBy: currentSortBy,
      sortDirection: currentSortDirection,
      attributeFilters: currentAttributeFilters,
      currencyCode,
    },
    buildCatalogFacetLabels(locale),
  );

  const updateParam = (key: string, value: string) => {
    const params = new URLSearchParams(searchParams.toString());
    if (value) {
      params.set(key, value);
    } else {
      params.delete(key);
    }
    // Reset page to 1 when filters change
    if (key !== "page") {
      params.delete("page");
    }
    startTransition(() => {
      router.push(`/${locale}/products?${params.toString()}`);
    });
  };

  const resetAll = () => {
    startTransition(() => {
      router.push(
        resetCatalogFilters(`/${locale}/products`, new URLSearchParams(searchParams.toString())),
      );
    });
  };

  const hasActiveFilters =
    Boolean(currentSearch) ||
    Boolean(currentCategory) ||
    currentAttributeFilters.length > 0 ||
    currentSortBy !== "published_at" ||
    currentSortDirection !== "desc";

  return (
    <aside aria-label={facetPanel.title} className="min-w-0 space-y-4 rounded-lg border border-border bg-card p-4">
      <div className="flex min-w-0 flex-col gap-3">
        <form
          className="relative min-w-0"
          role="search"
          aria-label={t("searchPlaceholder")}
          onSubmit={(event) => {
            event.preventDefault();
            const search = new FormData(event.currentTarget).get("search");
            if (typeof search === "string") updateParam("search", search.trim());
          }}
        >
          <Input
            key={currentSearch}
            type="search"
            name="search"
            aria-label={t("searchPlaceholder")}
            defaultValue={currentSearch}
            placeholder={t("searchPlaceholder")}
            className="h-10 bg-background pe-11"
          />
          <button
            type="submit"
            aria-label={t("searchSubmit")}
            disabled={isPending}
            className="absolute inset-e-1 top-1 inline-flex size-8 items-center justify-center rounded text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-50"
          >
            <Search aria-hidden="true" className="size-4" />
          </button>
        </form>

        {/* Controls Container */}
        <div className="grid min-w-0 grid-cols-1 gap-2.5 sm:grid-cols-2 lg:grid-cols-1">
          {/* Category Selector */}
          <div className="min-w-0">
            <NativeSelect
              aria-label={t("allCategories")}
              value={currentCategory}
              onChange={(e) => updateParam("category_id", e.target.value)}
              className="h-10 min-w-0"
            >
              <option value="">
                {t("allCategories")}
              </option>
              {categoryOptions.map((opt) => (
                <option key={opt.value} value={opt.value}>
                  {opt.label}
                </option>
              ))}
            </NativeSelect>
          </div>

          {/* Sort By Selector */}
          <div className="min-w-0">
            <NativeSelect
              aria-label={t("sortBy")}
              value={`${currentSortBy}:${currentSortDirection}`}
              onChange={(e) => {
                const [by, dir] = e.target.value.split(":");
                const params = new URLSearchParams(searchParams.toString());
                params.set("sort_by", by);
                params.set("sort_direction", dir);
                params.delete("page");
                startTransition(() => {
                  router.push(`/${locale}/products?${params.toString()}`);
                });
              }}
              className="h-10 min-w-0"
            >
              <option value="published_at:desc">
                {t("sortNewest")}
              </option>
              <option value="published_at:asc">
                {t("sortOldest")}
              </option>
              <option value="created_at:desc">
                {t("sortCreated")}
              </option>
            </NativeSelect>
          </div>

          {/* Reset Filters */}
          {hasActiveFilters && (
            <button
              type="button"
              onClick={resetAll}
              disabled={isPending}
              className="inline-flex h-10 items-center gap-1.5 rounded-xl border border-border bg-background px-3 text-xs font-medium text-muted-foreground hover:bg-accent hover:text-foreground transition disabled:opacity-50"
              title={t("resetFilters")}
            >
              <RotateCcw className="h-3.5 w-3.5" />
              <span className="inline">
                {t("resetFilters")}
              </span>
            </button>
          )}
        </div>
      </div>

      {/* Facet panel: owner-counted buckets, every bucket toggles one `code=value` in the URL */}
      <div className="border-t border-border pt-3">
        <div className="flex items-center justify-between gap-3">
          <span className="inline-flex items-center gap-1.5 text-xs font-semibold uppercase tracking-wide text-muted-foreground">
            <ListFilter className="h-3.5 w-3.5" />
            {facetPanel.title}
          </span>
          {facetPanel.clearHref && (
            <Link
              href={facetPanel.clearHref}
              className="text-xs font-medium text-muted-foreground hover:text-foreground transition"
            >
              {facetPanel.clearLabel}
            </Link>
          )}
        </div>

        {facetPanel.showEmptyState ? (
          <p className="mt-2 text-xs text-muted-foreground">
            {facetPanel.emptyMessage}
          </p>
        ) : (
          <div className="mt-3 grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-1">
            {facetPanel.facets.map((facet) => (
              <div key={facet.code} className="space-y-1.5">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs font-semibold text-foreground">
                    {facet.label}
                  </span>
                  {facet.clearHref && (
                    <Link
                      href={facet.clearHref}
                      className="text-[11px] font-medium text-muted-foreground hover:text-foreground transition"
                    >
                      {facet.clearLabel}
                    </Link>
                  )}
                </div>

                {facet.unboundedHint && (
                  <p className="text-[11px] text-muted-foreground">
                    {facet.unboundedHint}
                  </p>
                )}

                <ul className="space-y-1">
                  {facet.values.map((bucket) => (
                    <li key={bucket.value}>
                      <Link
                        href={bucket.href}
                        aria-pressed={bucket.selected}
                        className={`flex items-center justify-between gap-2 rounded-lg px-2 py-1 text-xs transition ${
                          bucket.selected
                            ? "bg-primary/10 font-medium text-foreground"
                            : "text-muted-foreground hover:bg-accent hover:text-foreground"
                        }`}
                      >
                        <span className="truncate">
                          <span className="mr-1.5 font-mono text-[10px] text-muted-foreground">
                            {bucket.marker}
                          </span>
                          {bucket.label}
                        </span>
                        <span className="tabular-nums text-[11px] text-muted-foreground">
                          {bucket.countLabel}
                        </span>
                      </Link>
                    </li>
                  ))}
                </ul>

                {facet.truncatedHint && (
                  <p className="text-[11px] text-muted-foreground">
                    {facet.truncatedHint}
                  </p>
                )}
              </div>
            ))}
          </div>
        )}
      </div>
    </aside>
  );
}
