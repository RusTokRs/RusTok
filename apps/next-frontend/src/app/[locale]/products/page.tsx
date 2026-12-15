/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { Suspense } from "react";
import { PublishedCategoryLayout } from "@rustok/pages-frontend";
import { forLocale, getTranslations } from "@rustok/next-fluent/server";
import { cleanStorefrontHref } from "@/shared/locale/public-path";
import { readStorefrontLocaleMode } from "@/shared/locale/read-storefront-mode";
import { localizedPath } from "@/shared/seo/site";
import { storefrontGraphql } from "@/shared/lib/graphql.server";
import { getStorefrontTenantSlug } from "@/shared/api/modules";
import { buildRequestSeoMetadata } from "@/shared/seo/request-site.server";
import { resolveSeoPageContextForRoute } from "@/shared/seo/runtime";
import {
  buildCatalogFacetCodes,
  CatalogCategoryHeader,
  CatalogPriceControl,
  parseCatalogPriceRange,
  CatalogBrandDirectory,
  CatalogReadUnavailable,
  fetchStorefrontCatalogFacets,
  loadStorefrontCatalog,
  normalizeCatalogSort,
  parseAttributeFilters,
  parseCatalogPage,
  parseCatalogPageSize,
  parseCatalogView,
  parseBrandDirectorySearch,
  parseCatalogTagId,
  parseCatalogBrandId,
  catalogNavigationParams,
  serializeAttributeFilters,
  ProductGrid,
} from "@rustok/product-frontend";
import type { ProductCatalogFacet } from "@rustok/product-frontend";

interface ProductsPageProps {
  params: Promise<{ locale: string }>;
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}

export async function generateMetadata({
  params,
}: {
  params: Promise<{ locale: string }>;
}): Promise<Metadata> {
  const { locale } = await params;
  const catalogText = await forLocale(locale, "Catalog");
  const path = "/products";
  const seoResolution = await resolveSeoPageContextForRoute({
    locale,
    route: path,
  });

  return buildRequestSeoMetadata({
    locale,
    title: `${catalogText("title")} | RusToK`,
    description: catalogText("subtitle"),
    path,
    context: seoResolution.context,
  });
}

export default async function ProductsCatalogPage({
  params,
  searchParams,
}: ProductsPageProps) {
  const { locale } = await params;
  const query = await searchParams;
  const tenantSlug = getStorefrontTenantSlug();

  const search = typeof query.search === "string" ? query.search : undefined;
  const categoryId =
    typeof query.category_id === "string" ? query.category_id : undefined;
  const tagId = parseCatalogTagId(query.tag_id);
  if (query.tag_id !== undefined && !tagId) notFound();
  const brandId = parseCatalogBrandId(query.brand_id);
  if (query.brand_id !== undefined && !brandId) notFound();
  const { sortBy, sortDirection } = normalizeCatalogSort(query.sort_by, query.sort_direction);
  const page = parseCatalogPage(query.page);
  const view = parseCatalogView(query.view);
  const brandSearch = parseBrandDirectorySearch(query.brand_search);
  const perPage = parseCatalogPageSize(query.per_page);
  const rawCurrency = typeof query.currency === "string" ? query.currency.trim() : undefined;
  const currencyCode = rawCurrency && /^[A-Za-z]{3}$/.test(rawCurrency)
    ? rawCurrency.toUpperCase() : undefined;
  const attributeFilters = parseAttributeFilters(
    typeof query.attribute_filters === "string"
      ? query.attribute_filters
      : undefined
  );

  const price = parseCatalogPriceRange(query.min_price, query.max_price, rawCurrency);
  const range = price.kind === "active" ? price.range : undefined;
  const filter = {
    search,
    categoryId,
    tagId,
    brandId,
    sortBy,
    sortDirection,
    currencyCode,
    ...range,
    attributeFilters: attributeFilters.length > 0 ? attributeFilters : undefined,
  };
  const result = price.kind === "invalid" ? null : await loadStorefrontCatalog(
    storefrontGraphql, locale, { ...filter, page, perPage, probePriceFilter: true }, tenantSlug,
  );
  const priceError = price.kind === "invalid" ? "invalid"
    : range && result?.products.status === "rejected" ? "unavailable" : undefined;
  const products = !priceError && result ? result.products : { status: "rejected" as const, reason: priceError };
  const searchOptions = result?.searchOptions ?? { status: "rejected" as const, reason: priceError };
  const catalogText = await getTranslations("Catalog");
  const catalogPath = localizedPath(locale, "/products");
  const catalogQuery = catalogNavigationParams({
    categoryId: categoryId ?? "", tagId, brandId, currencyCode, sortBy, sortDirection, view, brandSearch, perPage, ...range,
  }, serializeAttributeFilters(attributeFilters), search);
  const brandDirectoryControls = new URLSearchParams(catalogQuery);
  if (page > 1) brandDirectoryControls.set("page", String(page));
  const retryPath = products.status === "rejected" && await readStorefrontLocaleMode() === "shopper"
    ? cleanStorefrontHref(catalogPath, locale)
    : catalogPath;
  const options = searchOptions.status === "fulfilled" ? searchOptions.value : null;

  // Facets describe the whole filtered catalog, so they are requested once per page render with
  // the same controls the grid uses — minus pagination. Counting is optional: an owner without the
  // facet capability must not take the catalog page down with it.
  let facets: ProductCatalogFacet[] = [];
  let filtersUnavailable = searchOptions.status === "rejected";
  if (products.status === "fulfilled" && options) {
    try {
      facets = await fetchStorefrontCatalogFacets(
        storefrontGraphql, locale, filter, buildCatalogFacetCodes(options), tenantSlug,
      );
    } catch {
      filtersUnavailable = true;
    }
  }

  return (
    <main className="min-h-screen bg-background">
      <div className="mx-auto max-w-7xl px-4 sm:px-6 lg:px-8 py-10 space-y-8">
        <CatalogCategoryHeader
          locale={locale}
          categoryId={categoryId}
          view={view}
          brandSearch={brandSearch}
          tagId={tagId}
          brandId={brandId}
          {...range}
          categoryOptions={options?.categoryOptions}
          currencyCode={currencyCode}
          decoration={!tagId && !brandId && products.status === "fulfilled" ? (
            <Suspense fallback={null}>
              <PublishedCategoryLayout locale={locale} tenantSlug={tenantSlug} />
            </Suspense>
          ) : undefined}
        />

        {products.status === "fulfilled" ? (
          <>
            {filtersUnavailable && (
              <p role="status" className="text-sm text-muted-foreground">
                {catalogText("filtersUnavailable")}
              </p>
            )}
            <ProductGrid
              products={products.value.items}
              total={products.value.total}
              currentPage={products.value.page}
              perPage={products.value.perPage}
              hasNext={products.value.hasNext}
              locale={locale}
              view={view}
              brandSearch={brandSearch}
              pagination={{ path: catalogPath, query: Object.fromEntries(catalogQuery), standalone: true }}
              categoryOptions={options?.categoryOptions}
              attributeOptions={options?.attributeOptions}
              currentSearch={search}
              currentCategory={categoryId}
              currentTag={tagId}
              currentBrand={brandId}
              {...range}
              priceControl={
                <CatalogPriceControl
                  key={JSON.stringify([currencyCode, range])}
                  path={catalogPath}
                  controls={catalogQuery.toString()}
                  currency={currencyCode && /^[A-Z]{3}$/.test(currencyCode) ? currencyCode : undefined}
                  range={range}
                  available={products.value.priceFilterAvailable === true}
                />
              }
              brandDirectory={
                <Suspense fallback={null}>
                  <CatalogBrandDirectory locale={locale} tenantSlug={tenantSlug} path={catalogPath}
                    controls={brandDirectoryControls.toString()} currentBrand={brandId} rawSearch={query.brand_search} />
                </Suspense>
              }
              currentSortBy={sortBy}
              currentSortDirection={sortDirection}
              currentAttributeFilters={attributeFilters}
              facets={facets}
              facetsUnavailable={filtersUnavailable}
              currencyCode={currencyCode}
            />
          </>
        ) : (
          <CatalogReadUnavailable locale={locale} path={retryPath} page={page} controls={{ ...filter, view, brandSearch, perPage }} priceError={priceError} />
        )}
      </div>
    </main>
  );
}
