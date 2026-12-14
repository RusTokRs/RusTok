/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

const MAX_CATALOG_PAGE = 2_147_483_647;

/** Only whole ASCII decimals within the GraphQL Int range are routable. */
export function parseCatalogPage(value: string | string[] | undefined): number {
  if (typeof value !== "string" || !value || /[^0-9]/.test(value))
    return 1;
  const page = Number(value);
  return Number.isSafeInteger(page) && page >= 1 && page <= MAX_CATALOG_PAGE
    ? page
    : 1;
}

// Match the Product owner's four date orderings. Treat each invalid URL value
// as absent, rather than turning the whole catalog into a transport error.
export function normalizeCatalogSort(by: unknown, direction: unknown) {
  return {
    sortBy: typeof by === "string" && by.trim() === "created_at" ? "created_at" : "published_at",
    sortDirection: typeof direction === "string" && direction.trim() === "asc" ? "asc" : "desc",
  };
}

export const catalogSortOptions = [
  { by: "published_at", direction: "desc", label: "sortNewest" },
  { by: "published_at", direction: "asc", label: "sortOldest" },
  { by: "created_at", direction: "desc", label: "sortCreated" },
  { by: "created_at", direction: "asc", label: "sortCreatedOldest" },
] as const;

type CatalogQuery = Record<string, string | string[] | undefined>;

function catalogQueryParams(query: CatalogQuery | URLSearchParams): URLSearchParams {
  if (query instanceof URLSearchParams) return new URLSearchParams(query);
  const params = new URLSearchParams();
  for (const [key, raw] of Object.entries(query)) {
    if (raw === undefined) continue;
    for (const value of typeof raw === "string" ? [raw] : raw)
      params.append(key, value);
  }
  return params;
}

function catalogHref(path: string, params: URLSearchParams): string {
  const query = params.toString();
  return query ? `${path}?${query}` : path;
}

export function catalogPageHref(path: string, query: CatalogQuery, page: number): string {
  const params = catalogQueryParams(query);
  if (page > 1) params.set("page", String(page));
  else params.delete("page");
  return catalogHref(path, params);
}

// Clearing discovery controls must not discard currency or other unrelated route context.
export function resetCatalogFilters(path: string, query: CatalogQuery | URLSearchParams): string {
  const params = catalogQueryParams(query);
  for (const key of [
    "search", "category_id", "sort_by", "sort_direction", "attribute_filters", "page",
  ]) {
    params.delete(key);
  }
  return catalogHref(path, params);
}

export function catalogPageTargets(
  page: number,
  perPage: number,
  total: number,
  hasNext: boolean,
  empty: boolean,
) {
  if (empty) return { previous: page > 1 ? 1 : null, next: null };
  const last = Math.min(MAX_CATALOG_PAGE, Math.max(1, Math.ceil(total / perPage)));
  return {
    previous: page > 1 ? page - 1 : null,
    next: hasNext && page < last ? page + 1 : null,
  };
}
