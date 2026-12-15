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

import type { ReactNode } from "react";
import { useId, useTransition } from "react";
import { useTranslations } from "@rustok/next-fluent/client";
import { Input, Label, NativeSelect } from "@rustok/ui-controls";
import { Button, buttonVariants } from "@/shared/ui/base/button";
import Link from "@/shared/locale/shopper-navigation";
import { useStorefrontRouter as useRouter } from "@/shared/locale/shopper-navigation";
import {
  ChevronDown,
  ListFilter,
  SlidersHorizontal,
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
  parseAttributeFilters,
  serializeAttributeFilters,
  type CatalogFacetView,
} from "../catalog/facets";
import { catalogNavigationParams, resetCatalogFilters, type CatalogPageSize, type CatalogViewMode } from "../catalog/pagination";

const visibleFacetBuckets = 6;

function FacetBuckets({ facet, compact }: { facet: CatalogFacetView; compact: boolean }) {
  const t = useTranslations("Catalog");
  const disclosureId = useId();
  const listId = `${disclosureId}-values`;
  const hasOverflow = compact && facet.values.some((bucket, index) => index >= visibleFacetBuckets && !bucket.selected);

  return (
    <>
      {hasOverflow && (
        <input id={disclosureId} type="checkbox" aria-controls={listId} autoComplete="off"
          className="peer/facet-buckets sr-only" />
      )}
      {/* A single list preserves the owner's order when values become visible or selected. */}
      <ul id={listId} className="space-y-1 peer-checked/facet-buckets:[&>[data-overflow]]:block">
        {facet.values.map((bucket, index) => {
          const overflow = hasOverflow && index >= visibleFacetBuckets && !bucket.selected;
          return (
            <li key={bucket.value} data-overflow={overflow ? "" : undefined} className={overflow ? "hidden" : undefined}>
              <Link
                href={bucket.href}
                prefetch={false}
                aria-pressed={bucket.selected}
                className={`flex items-center justify-between gap-2 rounded-lg px-2 py-1 text-xs transition ${
                  bucket.selected
                    ? "bg-primary/10 font-medium text-foreground"
                    : "text-muted-foreground hover:bg-accent hover:text-foreground"
                }`}
              >
                <span className="min-w-0 [overflow-wrap:anywhere]">
                  <span className="me-1.5 font-mono text-[10px] text-muted-foreground">
                    {bucket.marker}
                  </span>
                  {bucket.label}
                </span>
                <span className="tabular-nums text-[11px] text-muted-foreground">
                  {bucket.countLabel}
                </span>
              </Link>
            </li>
          );
        })}
      </ul>
      {hasOverflow && (
        <Label
          htmlFor={disclosureId}
          className={buttonVariants({
            variant: "ghost",
            size: "sm",
            className: "h-9 max-w-full cursor-pointer whitespace-normal text-start peer-focus-visible/facet-buckets:ring-2 peer-focus-visible/facet-buckets:ring-ring peer-checked/facet-buckets:[&>[data-more]]:hidden peer-checked/facet-buckets:[&>[data-fewer]]:inline peer-checked/facet-buckets:[&>svg]:rotate-180",
          })}
        >
          <span data-more="">{t("facetShowMore")}</span>
          <span data-fewer="" className="hidden">{t("facetShowFewer")}</span>
          <span className="sr-only">{": "}<bdi>{facet.label}</bdi></span>
          <ChevronDown aria-hidden="true" className="size-3.5 shrink-0" />
        </Label>
      )}
    </>
  );
}

interface ProductFiltersProps {
  categoryOptions: ProductCatalogSearchOption[];
  locale: string;
  currentSearch?: string;
  view?: CatalogViewMode;
  perPage?: CatalogPageSize;
  brandSearch?: string;
  currentCategory?: string;
  currentTag?: string;
  currentBrand?: string;
  minPrice?: string;
  maxPrice?: string;
  priceControl?: ReactNode;
  brandDirectory?: ReactNode;
  currentSortBy?: string;
  currentSortDirection?: string;
  currentAttributeFilters?: string[];
  facets?: ProductCatalogFacet[];
  compactFacets?: boolean;
  hasAttributeOptions?: boolean;
  facetsUnavailable?: boolean;
  currencyCode?: string;
}

export function ProductFilters({
  categoryOptions,
  locale,
  currentSearch = "",
  view,
  perPage,
  brandSearch,
  currentCategory = "",
  currentTag,
  currentBrand,
  minPrice,
  maxPrice,
  priceControl,
  brandDirectory,
  currentSortBy = "published_at",
  currentSortDirection = "desc",
  currentAttributeFilters = [],
  facets = [],
  compactFacets = false,
  hasAttributeOptions = false,
  facetsUnavailable = false,
  currencyCode,
}: ProductFiltersProps) {
  const router = useRouter();
  const [isPending, startTransition] = useTransition();
  const t = useTranslations("Catalog");
  const attributesId = useId();
  const visibilityId = useId();
  const panelId = `${visibilityId}-panel`;
  const appliedAttributes = serializeAttributeFilters(currentAttributeFilters);

  // The panel is a pure view over the owner's counts and the current route state: every bucket is
  // a link that toggles one `code=value` selection, so deep links stay shareable and the component
  // keeps no client-side filter state.
  const facetPanel = buildCatalogFacetFiltersView(
    `/${locale}/products`,
    facets,
    {
      search: currentSearch,
      view,
      perPage,
      brandSearch,
      categoryId: currentCategory,
      tagId: currentTag,
      brandId: currentBrand,
      minPrice,
      maxPrice,
      sortBy: currentSortBy,
      sortDirection: currentSortDirection,
      attributeFilters: currentAttributeFilters,
      currencyCode,
    },
    buildCatalogFacetLabels(locale),
  );

  const appliedParams = () => catalogNavigationParams({
    categoryId: currentCategory, view, perPage, brandSearch, tagId: currentTag, brandId: currentBrand, minPrice, maxPrice, currencyCode,
    sortBy: currentSortBy, sortDirection: currentSortDirection,
  }, serializeAttributeFilters(currentAttributeFilters), currentSearch);
  const updateParam = (key: string, value: string) => {
    const params = appliedParams();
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
        resetCatalogFilters(`/${locale}/products`, appliedParams()),
      );
    });
  };

  const hasActiveFilters =
    Boolean(currentSearch) ||
    Boolean(currentCategory) || Boolean(currentTag) || Boolean(currentBrand) || minPrice !== undefined || maxPrice !== undefined ||
    currentAttributeFilters.length > 0 ||
    currentSortBy !== "published_at" ||
    currentSortDirection !== "desc";

  const filters = (
    <aside id={panelId} aria-label={facetPanel.title} aria-busy={isPending}
      className="hidden min-w-0 space-y-4 rounded-lg border border-border bg-card p-4 aria-busy:opacity-70 peer-checked/catalog-filters:block lg:block">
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

      {(hasAttributeOptions || currentAttributeFilters.length > 0) && (
        <form
          className="min-w-0 space-y-2 border-t border-border pt-3"
          aria-label={t("attributeFiltersLabel")}
          onSubmit={(event) => {
            event.preventDefault();
            const value = new FormData(event.currentTarget).get("attribute_filters");
            if (typeof value === "string") {
              updateParam("attribute_filters", serializeAttributeFilters(parseAttributeFilters(value)));
            }
          }}
        >
          <Label htmlFor={attributesId}>{t("attributeFiltersLabel")}</Label>
          <Input
            id={attributesId}
            key={appliedAttributes}
            type="text"
            name="attribute_filters"
            defaultValue={appliedAttributes}
            aria-describedby={`${attributesId}-help`}
            spellCheck={false}
            autoCapitalize="off"
            className="h-10 min-w-0 bg-background"
          />
          <p id={`${attributesId}-help`} className="text-xs text-muted-foreground">
            {t("attributeFiltersHelp")}
          </p>
          <Button type="submit" variant="outline" size="sm" disabled={isPending}>
            {t("applyAttributeFilters")}
          </Button>
        </form>
      )}

      {/* Facet panel: owner-counted buckets, every bucket toggles one `code=value` in the URL */}
      {(!facetsUnavailable || facetPanel.clearHref) && (
        <div className="border-t border-border pt-3">
          <div className="flex items-center justify-between gap-3">
            <span className="inline-flex items-center gap-1.5 text-xs font-semibold uppercase tracking-wide text-muted-foreground">
              <ListFilter className="h-3.5 w-3.5" />
              {facetPanel.title}
            </span>
            {facetPanel.clearHref && (
              <Link
                href={facetPanel.clearHref}
                prefetch={false}
                className="text-xs font-medium text-muted-foreground hover:text-foreground transition"
              >
                {facetPanel.clearLabel}
              </Link>
            )}
          </div>

          {facetPanel.showEmptyState ? (
            !facetsUnavailable && (
              <p className="mt-2 text-xs text-muted-foreground">{facetPanel.emptyMessage}</p>
            )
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
                        prefetch={false}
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

                  <FacetBuckets facet={facet} compact={compactFacets} />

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
      )}
      {priceControl}
      {brandDirectory}
    </aside>
  );

  return (
    <div className="min-w-0">
      {/* Native checked state keeps the one sidebar usable before hydration and stable across AJAX refinements. */}
      <input
        id={visibilityId}
        type="checkbox"
        aria-controls={panelId}
        autoComplete="off"
        className="peer/catalog-filters sr-only lg:hidden"
      />
      <Label
        htmlFor={visibilityId}
        className={buttonVariants({
          variant: "outline",
          size: "lg",
          className: "inline-flex h-11 max-w-full cursor-pointer whitespace-normal text-start peer-checked/catalog-filters:mb-3 peer-checked/catalog-filters:border-primary peer-focus-visible/catalog-filters:ring-2 peer-focus-visible/catalog-filters:ring-ring lg:hidden",
        })}
      >
        <SlidersHorizontal aria-hidden="true" className="size-4 shrink-0" />
        {t("filterDisclosure")}
      </Label>
      {filters}
    </div>
  );
}
