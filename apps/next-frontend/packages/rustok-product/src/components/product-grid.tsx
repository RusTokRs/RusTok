import type { ReactNode } from "react";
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
import { ChevronLeft, ChevronRight, LayoutGrid, List, PackageOpen, X } from "lucide-react";
import { Button, buttonVariants } from "@/shared/ui/base/button";
import { paginationItems } from "@rustok/ui-grid";
import { forLocale } from "@rustok/next-fluent/server";
import type {
  ProductCatalogFacet,
  ProductCatalogSearchOption,
  StorefrontProductListItem,
} from "../api/types";
import {
  catalogPageHref,
  catalogPageSizeHref,
  catalogPageSizes,
  parseCatalogPageSize,
  catalogViewHref,
  type CatalogViewMode,
  catalogPageTargets,
  standaloneCatalogCardQuery,
  standaloneCatalogPageTargets,
  verifiedCatalogLastPage,
  catalogSortOptions,
  clearCatalogSearchHref,
  clearCatalogPriceHref,
  catalogAppliedAttributesHref,
  recoverEmptyCatalogHref,
  type CatalogQuery,
} from "../catalog/pagination";
import { parseCatalogPriceRange } from "../catalog/price-range";
import { appliedCatalogAttributeChips, serializeAttributeFilters, toggleAttributeFilter } from "../catalog/facets";
import { CatalogPageLink, CatalogResultsNavigation } from "./catalog-results-navigation";
import { ProductCard } from "./product-card";
import { ProductFilters } from "./product-filters";

function ResultsContainer({ resultsHref, label, children }: {
  resultsHref?: string;
  label: string;
  children: ReactNode;
}) {
  return resultsHref
    ? <CatalogResultsNavigation resultsHref={resultsHref} label={label}>{children}</CatalogResultsNavigation>
    : <div className="min-w-0 space-y-4">{children}</div>;
}

interface ProductGridProps {
  products: StorefrontProductListItem[];
  total: number;
  currentPage: number;
  perPage: number;
  hasNext: boolean;
  locale: string;
  categoryOptions?: ProductCatalogSearchOption[];
  attributeOptions?: ProductCatalogSearchOption[];
  currentSearch?: string;
  view?: CatalogViewMode;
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
  facetsUnavailable?: boolean;
  currencyCode?: string;
  showFilters?: boolean;
  /** Omit on embedded previews that do not own a paginated route. */
  pagination?: { path: string; query: CatalogQuery; standalone?: boolean };
}

export async function ProductGrid({
  products,
  total,
  currentPage,
  perPage,
  hasNext,
  locale,
  categoryOptions = [],
  attributeOptions = [],
  currentSearch = "",
  view = "grid",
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
  facetsUnavailable = false,
  currencyCode,
  showFilters = true,
  pagination,
}: ProductGridProps) {
  const t = await forLocale(locale, "Catalog");
  const list = Boolean(pagination) && view === "list";
  const totalPages = Math.max(1, Math.ceil(total / perPage));

  const numbered = pagination?.standalone === true;
  const requestedSize = numbered ? parseCatalogPageSize(pagination?.query.per_page) : undefined;
  const PagerLink = numbered ? CatalogPageLink : Link;
  const resultsHref = pagination?.standalone
    ? catalogPageHref(pagination.path, pagination.query, currentPage)
    : undefined;
  const cardQuery = pagination?.standalone
    ? standaloneCatalogCardQuery(pagination.query, currentPage)
    : pagination?.query;
  const last = numbered ? verifiedCatalogLastPage(currentPage, perPage, total, hasNext, products.length) : null;
  const pageItems = last !== null ? paginationItems(currentPage, last) : null;
  const { previous, next } = numbered
    ? standaloneCatalogPageTargets(currentPage, hasNext, products.length === 0)
    : catalogPageTargets(currentPage, perPage, total, hasNext, products.length === 0);
  const nextHref = pagination && next !== null
    ? catalogPageHref(pagination.path, pagination.query, next)
    : null;
  const appliedSearch = currentSearch.trim();
  const recoveryContext = {
    categoryId: currentCategory,
    view,
    perPage: requestedSize,
    brandSearch,
    tagId: currentTag,
    brandId: currentBrand,
    minPrice,
    maxPrice,
    currencyCode,
    sortBy: currentSortBy,
    sortDirection: currentSortDirection,
  };
  // A fulfilled scoped list is the admission proof for active bounds. The capability probe
  // only answers whether the sidebar should offer a new price filter.
  const price = pagination?.standalone && showFilters ? parseCatalogPriceRange(minPrice, maxPrice, currencyCode) : null;
  let appliedPrice: string | null = null;
  if (price?.kind === "active" && currencyCode) {
    const { minPrice: min, maxPrice: max } = price.range;
    if (min !== undefined && max !== undefined)
      appliedPrice = t("appliedPriceBetween", { min, max, currency: currencyCode });
    else if (min !== undefined) appliedPrice = t("appliedPriceFrom", { min, currency: currencyCode });
    else if (max !== undefined) appliedPrice = t("appliedPriceThrough", { max, currency: currencyCode });
  }
  const clearSearchHref = pagination && showFilters && appliedSearch
    ? clearCatalogSearchHref(pagination.path, recoveryContext, serializeAttributeFilters(currentAttributeFilters))
    : null;
  const appliedChips = pagination && showFilters
    ? appliedCatalogAttributeChips(currentAttributeFilters, facets, attributeOptions)
    : [];
  const recoveryHref = pagination && showFilters && total === 0 && products.length === 0 &&
    (appliedSearch || currentAttributeFilters.length > 0)
    ? recoverEmptyCatalogHref(pagination.path, recoveryContext)
    : null;
  const previousHref = pagination && previous !== null && !recoveryHref
    ? catalogPageHref(pagination.path, pagination.query, previous)
    : null;
  const activeSort = catalogSortOptions.find(
    ({ by, direction }) => by === currentSortBy && direction === currentSortDirection,
  ) ?? catalogSortOptions[0];
  const formattedPage = new Intl.NumberFormat(locale, { useGrouping: false });
  const pageLinkClass = numbered ? buttonVariants({ variant: "outline", size: "icon" }) : "inline-flex h-9 w-9 items-center justify-center rounded-xl border border-border bg-card text-foreground transition hover:bg-accent";

  return (
    <div className={showFilters ? "grid min-w-0 gap-5 lg:grid-cols-[15rem_minmax(0,1fr)] lg:items-start xl:gap-6" : "min-w-0"}>
      {showFilters && (
        <ProductFilters
          categoryOptions={categoryOptions}
          locale={locale}
          currentSearch={currentSearch}
          view={view}
          perPage={requestedSize}
          brandSearch={brandSearch}
          currentCategory={currentCategory}
          currentTag={currentTag}
          currentBrand={currentBrand}
          minPrice={minPrice}
          maxPrice={maxPrice}
          priceControl={priceControl}
          brandDirectory={brandDirectory}
          currentSortBy={currentSortBy}
          currentSortDirection={currentSortDirection}
          currentAttributeFilters={currentAttributeFilters}
          facets={facets}
          compactFacets={pagination?.standalone === true}
          hasAttributeOptions={attributeOptions.length > 0}
          facetsUnavailable={facetsUnavailable}
          currencyCode={currencyCode}
        />
      )}

      <ResultsContainer resultsHref={resultsHref} label={t("resultsRegion")}>
        {clearSearchHref && (
          <div className="flex min-w-0 flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-card px-4 py-3">
            <p className="min-w-0 text-sm [overflow-wrap:anywhere]">
              <span className="font-medium">{t("appliedSearchLabel")}{" "}</span>
              <bdi dir="auto">{appliedSearch}</bdi>
            </p>
            <Button asChild variant="outline" size="sm">
              <Link href={clearSearchHref} prefetch={false}>{t("clearSearch")}</Link>
            </Button>
          </div>
        )}
        {pagination && (appliedPrice || appliedChips.length > 0 || (showFilters && (currentTag || currentBrand))) && (
          <section aria-labelledby="catalog-applied-filters" className="space-y-2 rounded-lg border border-border bg-card px-4 py-3">
            <h2 id="catalog-applied-filters" className="text-sm font-medium">{t("appliedFilters")}</h2>
            <ul className="flex min-w-0 list-none flex-wrap gap-2">
              {appliedPrice && (
                <li className="min-w-0 max-w-full">
                  <Button asChild variant="outline" size="sm" className="h-auto min-h-8 max-w-full whitespace-normal text-start">
                    <Link
                      aria-label={t("removeAppliedPrice", { price: appliedPrice })}
                      href={clearCatalogPriceHref(pagination.path, recoveryContext,
                        serializeAttributeFilters(currentAttributeFilters), appliedSearch)}
                      prefetch={false}
                    >
                      <bdi className="min-w-0 [overflow-wrap:anywhere]">{appliedPrice}</bdi>
                      <X aria-hidden="true" className="size-3.5 shrink-0" />
                    </Link>
                  </Button>
                </li>
              )}
              {currentTag && (
                <li>
                  <Button asChild variant="outline" size="sm">
                    <Link
                      aria-label={t("removeTagFilter")}
                      href={catalogAppliedAttributesHref(pagination.path, { ...recoveryContext, tagId: undefined },
                        serializeAttributeFilters(currentAttributeFilters), appliedSearch)}
                      prefetch={false}
                    >
                      {t("activeTagFilter")}
                      <X aria-hidden="true" className="size-3.5 shrink-0" />
                    </Link>
                  </Button>
                </li>
              )}
              {currentBrand && (
                <li>
                  <Button asChild variant="outline" size="sm">
                    <Link
                      aria-label={t("removeBrandFilter")}
                      href={catalogAppliedAttributesHref(pagination.path, { ...recoveryContext, brandId: undefined },
                        serializeAttributeFilters(currentAttributeFilters), appliedSearch)}
                      prefetch={false}
                    >
                      {t("activeBrandFilter")}
                      <X aria-hidden="true" className="size-3.5 shrink-0" />
                    </Link>
                  </Button>
                </li>
              )}
              {appliedChips.map(({ code, value, attributeLabel, valueLabel }) => (
                <li key={JSON.stringify([code, value])} className="min-w-0 max-w-full">
                  <Button asChild variant="outline" size="sm" className="h-auto min-h-8 max-w-full whitespace-normal text-start">
                    <Link
                      aria-label={t("removeAppliedFilter", { attribute: attributeLabel, value: valueLabel })}
                      href={catalogAppliedAttributesHref(
                        pagination.path, recoveryContext,
                        serializeAttributeFilters(toggleAttributeFilter(currentAttributeFilters, code, value)),
                        appliedSearch,
                      )}
                      prefetch={false}
                    >
                      <span className="min-w-0 [overflow-wrap:anywhere]"><bdi>{attributeLabel}</bdi>{": "}<bdi>{valueLabel}</bdi></span>
                      <X aria-hidden="true" className="size-3.5 shrink-0" />
                    </Link>
                  </Button>
                </li>
              ))}
            </ul>
          </section>
        )}
        {pagination && (
          <div className="flex flex-wrap items-start justify-between gap-2 rounded-lg border border-border bg-card px-4 py-3">
            {products.length > 0 && (
              <p className="pt-1 text-sm text-muted-foreground">
                {t("pageStatus", {
                  first: (currentPage - 1) * perPage + 1,
                  last: (currentPage - 1) * perPage + products.length,
                  total,
                })}
              </p>
            )}
            <nav aria-label={t("viewMode")} className="flex flex-wrap gap-1">
              {([
                { mode: "grid", label: "viewGrid", Icon: LayoutGrid },
                { mode: "list", label: "viewList", Icon: List },
              ] as const).map(({ mode, label, Icon }) => (
                <Button key={mode} asChild variant={view === mode ? "secondary" : "outline"} size="sm">
                  <Link
                    aria-current={view === mode ? "true" : undefined}
                    href={catalogViewHref(pagination.path, pagination.query, currentPage, mode)}
                    prefetch={false}
                  >
                    <Icon aria-hidden="true" className="size-4" />
                    {t(label)}
                  </Link>
                </Button>
              ))}
            </nav>
            {pagination.standalone && (
              <nav aria-label={t("pageSize")} className="flex flex-wrap items-center gap-1">
                <span aria-hidden="true" className="me-1 text-sm text-muted-foreground">{t("pageSize")}</span>
                {catalogPageSizes.map((size) => requestedSize === size ? (
                  <span key={size} aria-current="true" className={buttonVariants({ variant: "secondary", size: "sm" })}>
                    <span className="sr-only">{t("pageSizeOption", { size: formattedPage.format(size) })}</span>
                    <span aria-hidden="true">{formattedPage.format(size)}</span>
                  </span>
                ) : (
                  <Button key={size} asChild variant="outline" size="sm">
                    <Link
                      aria-label={t("pageSizeOption", { size: formattedPage.format(size) })}
                      href={catalogPageSizeHref(pagination.path, pagination.query, size)}
                      prefetch={false}
                    >
                      {formattedPage.format(size)}
                    </Link>
                  </Button>
                ))}
              </nav>
            )}
            <details key={activeSort.label} className="ms-auto min-w-0 text-sm">
              <summary className="cursor-pointer rounded px-2 py-1 font-medium hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring">
                {t("sortBy")}: {t(activeSort.label)}
              </summary>
              <ul className="mt-1 space-y-1 rounded-lg border border-border bg-background p-1">
                {catalogSortOptions.map((option) => (
                  <li key={option.label}>
                    {option === activeSort ? (
                      <span aria-current="true" className="block rounded bg-accent px-2 py-1 font-medium">
                        {t(option.label)}
                      </span>
                    ) : (
                      <Link
                        href={catalogPageHref(pagination.path, {
                          ...pagination.query,
                          sort_by: option.by,
                          sort_direction: option.direction,
                        }, 1)}
                        className="block rounded px-2 py-1 hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
                      >
                        {t(option.label)}
                      </Link>
                    )}
                  </li>
                ))}
              </ul>
            </details>
          </div>
        )}
        {products.length === 0 ? (
          <div className="flex flex-col items-center justify-center rounded-2xl border border-dashed border-border bg-card/40 py-16 text-center">
            <div className="flex h-14 w-14 items-center justify-center rounded-2xl bg-muted/60 text-muted-foreground">
              <PackageOpen className="h-7 w-7" />
            </div>
            <h3 className="mt-4 text-base font-semibold text-foreground">
              {t(previousHref ? "emptyPage" : "empty")}
            </h3>
            {previousHref ? (
              <PagerLink href={previousHref} prefetch={numbered ? false : undefined} className="mt-4 text-sm underline">
                {t("firstPage")}
              </PagerLink>
            ) : recoveryHref && (
              <Button asChild variant="outline" size="sm" className="mt-4 h-auto whitespace-normal">
                <Link href={recoveryHref} prefetch={false}>{t("recoverEmptyResults")}</Link>
              </Button>
            )}
          </div>
        ) : (
          <>
            <ul className={list ? "grid list-none gap-3" : "grid list-none grid-cols-2 gap-3 sm:grid-cols-3 sm:gap-4 xl:grid-cols-4"}>
              {products.map((product) => (
                <li key={product.id} className="min-w-0">
                  <ProductCard
                    product={product}
                    locale={locale}
                    currencyCode={currencyCode}
                    catalogQuery={cardQuery}
                    layout={list ? "list" : undefined}
                  />
                </li>
              ))}
            </ul>

            {/* Pagination Controls */}
            {(previousHref || nextHref) && (
              <div className="flex justify-end border-t border-border pt-4">
                <nav aria-label={t("pageNavigation")} className={numbered ? "flex flex-wrap items-center justify-end gap-1 sm:gap-2" : "flex items-center gap-2"}>
                  {previousHref && (
                    <PagerLink
                      href={previousHref}
                      className={pageLinkClass}
                      aria-label={t("previousPage")}
                      rel="prev"
                      prefetch={numbered ? false : undefined}
                    >
                      <ChevronLeft aria-hidden="true" className="size-4 rtl:rotate-180" />
                    </PagerLink>
                  )}
                  {numbered && pagination ? (pageItems ?? [currentPage]).map((item, index) =>
                    item === null ? (
                      <span key={`gap-${index}`} aria-hidden="true" className="px-1 text-sm text-muted-foreground">…</span>
                    ) : item === currentPage ? (
                      <span key={item} aria-current="page" className="inline-flex h-9 min-w-9 items-center justify-center rounded-md border border-primary bg-primary/10 px-2 text-sm font-semibold tabular-nums">
                        <span className="sr-only">{t("pageNumber", { page: formattedPage.format(item) })}</span>
                        <span aria-hidden="true">{formattedPage.format(item)}</span>
                      </span>
                    ) : (
                      <Button key={item} asChild variant="outline" size="sm" className="h-9 min-w-9 px-2 tabular-nums">
                        <CatalogPageLink
                          href={catalogPageHref(pagination.path, pagination.query, item)}
                          aria-label={t("pageNumber", { page: formattedPage.format(item) })}
                          prefetch={false}
                        >
                          {formattedPage.format(item)}
                        </CatalogPageLink>
                      </Button>
                    )
                  ) : (
                    <span className="px-3 text-xs font-medium text-foreground">
                      {currentPage} / {totalPages}
                    </span>
                  )}
                  {nextHref && (
                    <PagerLink
                      href={nextHref}
                      className={pageLinkClass}
                      aria-label={t("nextPage")}
                      rel="next"
                      prefetch={numbered ? false : undefined}
                    >
                      <ChevronRight aria-hidden="true" className="size-4 rtl:rotate-180" />
                    </PagerLink>
                  )}
                </nav>
              </div>
            )}
          </>
        )}
      </ResultsContainer>
    </div>
  );
}
