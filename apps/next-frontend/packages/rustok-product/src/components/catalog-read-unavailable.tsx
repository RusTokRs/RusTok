/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { forLocale } from "@rustok/next-fluent/server";
import { Button } from "@/shared/ui/base/button";
import Link from "@/shared/locale/shopper-navigation";
import { parseAttributeFilter, serializeAttributeFilters } from "../catalog/facets";
import { catalogAppliedAttributesHref, type CatalogPageSize, type CatalogViewMode } from "../catalog/pagination";

interface CatalogReadUnavailableProps {
  locale: string;
  path: string;
  page: number;
  priceError?: "invalid" | "unavailable";
  controls: {
    search?: string;
    view?: CatalogViewMode;
    perPage?: CatalogPageSize;
    brandSearch?: string;
    categoryId?: string;
    tagId?: string;
    brandId?: string;
    minPrice?: string;
    maxPrice?: string;
    currencyCode?: string;
    sortBy: string;
    sortDirection: string;
    attributeFilters?: readonly string[];
  };
}

export async function CatalogReadUnavailable({ locale, path, page, controls, priceError }: CatalogReadUnavailableProps) {
  const catalog = await forLocale(locale, "Catalog");
  const attributeFilters = serializeAttributeFilters(
    (controls.attributeFilters ?? []).filter((entry) => parseAttributeFilter(entry) !== null),
  );
  const state = {
    categoryId: controls.categoryId ?? "",
    view: controls.view,
    perPage: controls.perPage,
    brandSearch: controls.brandSearch,
    tagId: controls.tagId,
    brandId: controls.brandId,
    minPrice: controls.minPrice,
    maxPrice: controls.maxPrice,
    currencyCode: controls.currencyCode,
    sortBy: controls.sortBy,
    sortDirection: controls.sortDirection,
  };
  const href = catalogAppliedAttributesHref(path, state, attributeFilters, controls.search, page);
  const removeBrand = controls.brandId
    ? catalogAppliedAttributesHref(path, { ...state, brandId: undefined }, attributeFilters, controls.search)
    : null;

  const clearPrice = priceError || controls.minPrice !== undefined || controls.maxPrice !== undefined
    ? catalogAppliedAttributesHref(path, { ...state, minPrice: undefined, maxPrice: undefined }, attributeFilters, controls.search)
    : null;
  return (
    <div className="space-y-2 rounded-lg border border-border p-4">
      <p role="alert" className="text-sm">{catalog(priceError === "invalid" ? "priceRangeInvalid" : priceError === "unavailable" ? "priceRangeUnavailable" : "unavailable")}</p>
      <div className="flex flex-wrap gap-2">
        {!priceError && (
          <Button asChild variant="outline" size="sm">
            <a href={href}>{catalog("shopRetry")}</a>
          </Button>
        )}
        {clearPrice && (
          <Button asChild variant="outline" size="sm">
            <Link href={clearPrice} prefetch={false}>{catalog("priceRangeClear")}</Link>
          </Button>
        )}
        {removeBrand && !priceError && (
          <Button asChild variant="outline" size="sm">
            <Link href={removeBrand} prefetch={false}>{catalog("removeBrandFilter")}</Link>
          </Button>
        )}
      </div>
    </div>
  );
}
