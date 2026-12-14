/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { forLocale } from "@rustok/next-fluent/server";
import { Button } from "@/shared/ui/base/button";
import { parseAttributeFilter, serializeAttributeFilters } from "../catalog/facets";
import { catalogAppliedAttributesHref } from "../catalog/pagination";

interface CatalogReadUnavailableProps {
  locale: string;
  path: string;
  page: number;
  controls: {
    search?: string;
    categoryId?: string;
    tagId?: string;
    currencyCode?: string;
    sortBy: string;
    sortDirection: string;
    attributeFilters?: readonly string[];
  };
}

export async function CatalogReadUnavailable({ locale, path, page, controls }: CatalogReadUnavailableProps) {
  const catalog = await forLocale(locale, "Catalog");
  const attributeFilters = serializeAttributeFilters(
    (controls.attributeFilters ?? []).filter((entry) => parseAttributeFilter(entry) !== null),
  );
  const href = catalogAppliedAttributesHref(path, {
    categoryId: controls.categoryId ?? "",
    tagId: controls.tagId,
    currencyCode: controls.currencyCode,
    sortBy: controls.sortBy,
    sortDirection: controls.sortDirection,
  }, attributeFilters, controls.search, page);

  return (
    <div className="space-y-2 rounded-lg border border-border p-4">
      <p role="alert" className="text-sm">{catalog("unavailable")}</p>
      <Button asChild variant="outline" size="sm">
        <a href={href}>{catalog("shopRetry")}</a>
      </Button>
    </div>
  );
}
