/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { parseCatalogPriceRange, type CatalogPriceRange } from "./price-range";
import { parseBrandDirectorySearch } from "./brand-directory-search";
import { parsePricingUuid } from "@rustok/pricing-frontend/core";

const MAX_CATALOG_PAGE = 2_147_483_647;
export const newestPublishedCatalogSort = {
  sortBy: "published_at",
  sortDirection: "desc",
} as const;
// Reserve the other half of Product's 16 KiB buyer URL budget for SKU and pricing selectors.
const MAX_CATALOG_CONTEXT_LENGTH = 8 * 1024;
const MAX_CATALOG_RETURN_CONTEXT_LENGTH = 16 * 1024;

/** A tag is an owner UUID, never a fuzzy label or multi-value selector. */
function parseCatalogExactId(value: unknown): string | undefined {
  if (typeof value !== "string" || value.length !== 36 ||
      !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(value) ||
      value === "00000000-0000-0000-0000-000000000000") return undefined;
  return value.toLowerCase();
}

export const parseCatalogTagId = parseCatalogExactId;
export const parseCatalogBrandId = parseCatalogExactId;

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
  { by: newestPublishedCatalogSort.sortBy, direction: newestPublishedCatalogSort.sortDirection, label: "sortNewest" },
  { by: "published_at", direction: "asc", label: "sortOldest" },
  { by: "created_at", direction: "desc", label: "sortCreated" },
  { by: "created_at", direction: "asc", label: "sortCreatedOldest" },
] as const;

// Keep the largest option within Product's MAX_PUBLISHED_PRODUCTS_PER_PAGE.
export const catalogPageSizes = [12, 24, 48] as const;
export type CatalogPageSize = (typeof catalogPageSizes)[number];

export function parseCatalogPageSize(value: unknown): CatalogPageSize {
  return value === "24" ? 24 : value === "48" ? 48 : catalogPageSizes[0];
}

/** First page in the new size; keep the rest of the admitted catalog scope. */
export function catalogPageSizeHref(path: string, query: CatalogQuery | URLSearchParams, size: CatalogPageSize): string {
  const params = storefrontCatalogContext(query);
  params.delete("page");
  if (size === catalogPageSizes[0]) params.delete("per_page");
  else params.set("per_page", String(size));
  return catalogHref(path, params);
}

export type CatalogViewMode = "grid" | "list";

/** Grid is canonical when view is absent, unsupported, or repeated. */
export function parseCatalogView(value: unknown): CatalogViewMode {
  return value === "list" ? "list" : "grid";
}

export function catalogViewHref(path: string, query: CatalogQuery | URLSearchParams, page: number, view: CatalogViewMode): string {
  const source = catalogQueryParams(query);
  const params = new URLSearchParams();
  for (const key of [
    "search", "category_id", "tag_id", "brand_id", "brand_search", "attribute_filters",
    "currency", "min_price", "max_price", "sort_by", "sort_direction",
  ]) {
    const values = source.getAll(key);
    if (values.length === 1) params.set(key, values[0]);
  }
  preserveCatalogPageSize(source, params);
  if (view === "list") params.set("view", view);
  return catalogPageHref(path, params, page);
}

export type CatalogQuery = Record<string, string | string[] | undefined>;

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

function preserveCatalogPageSize(source: URLSearchParams, target: URLSearchParams) {
  const sizes = source.getAll("per_page");
  const size = parseCatalogPageSize(sizes.length === 1 ? sizes[0] : undefined);
  if (size !== catalogPageSizes[0]) target.set("per_page", String(size));
}

/** Keep only discovery and presentation state. Product, SKU, cart, and quote selectors never enter it. */
export function storefrontCatalogContext(query: CatalogQuery | URLSearchParams): URLSearchParams {
  const source = catalogQueryParams(query);
  const result = new URLSearchParams();
  for (const key of ["search", "category_id", "tag_id", "brand_id", "sort_by", "sort_direction", "attribute_filters", "currency"]) {
    const values = source.getAll(key);
    if (values.length !== 1) continue;
    const value = values[0].trim();
    if (!value) continue;
    if (key === "tag_id" || key === "brand_id") {
      const id = parseCatalogExactId(values[0]);
      if (id) result.set(key, id);
      continue;
    }
    if (key === "search" && (value.length > 1022 || new TextEncoder().encode(value).length > 1022)) continue;
    if (key === "category_id" && !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(value)) continue;
    if (key === "sort_by" && value !== "published_at" && value !== "created_at") continue;
    if (key === "sort_direction" && value !== "asc" && value !== "desc") continue;
    if (key === "currency" && !/^[a-z]{3}$/i.test(value)) continue;
    result.set(key, key === "currency" ? value.toUpperCase() : value);
  }
  const readBound = (key: string) => source.has(key)
    ? source.getAll(key).length === 1 ? source.get(key) : null
    : undefined;
  const range = parseCatalogPriceRange(readBound("min_price"), readBound("max_price"), result.get("currency"));
  if (range.kind === "active") {
    if (range.range.minPrice !== undefined) result.set("min_price", range.range.minPrice);
    if (range.range.maxPrice !== undefined) result.set("max_price", range.range.maxPrice);
  }
  const brandSearchValues = source.getAll("brand_search");
  const brandSearch = parseBrandDirectorySearch(brandSearchValues.length === 1 ? brandSearchValues[0] : undefined);
  if (brandSearch) result.set("brand_search", brandSearch);
  const views = source.getAll("view");
  if (views.length === 1 && parseCatalogView(views[0]) === "list") result.set("view", "list");
  preserveCatalogPageSize(source, result);
  const pages = source.getAll("page");
  const page = parseCatalogPage(pages.length === 1 ? pages[0] : undefined);
  if (page > 1) result.set("page", String(page));
  return result;
}

/** Reserve space for buyer selectors on the outbound Product URL, not on catalog recovery links. */
export function storefrontProductCatalogContext(query: CatalogQuery | URLSearchParams): URLSearchParams {
  const result = storefrontCatalogContext(query);
  if (result.toString().length > MAX_CATALOG_CONTEXT_LENGTH) result.delete("attribute_filters");
  return result;
}

/** Use the admitted result page on card links, never mutating the filter forms' query. */
export function standaloneCatalogCardQuery(query: CatalogQuery, page: number): CatalogQuery {
  const current = parseCatalogPage(String(page));
  return { ...query, page: current > 1 ? String(current) : undefined };
}

export function storefrontCatalogReturnHref(locale: string, search: string): string {
  const path = `/${encodeURIComponent(locale)}/products`;
  const context = storefrontCatalogContext(new URLSearchParams(search));
  // Allow the full admitted buyer URL budget on return, without reapplying
  // the smaller card-link reserve or replaying arbitrarily large inputs.
  if (context.toString().length > MAX_CATALOG_RETURN_CONTEXT_LENGTH) context.delete("attribute_filters");
  return catalogHref(path, context);
}

/** Start at page one with newest-first ordering and only the optional authored category. */
export function newestPublishedCatalogHref(locale: string, categoryId: string | null = null): string {
  const { sortBy, sortDirection } = newestPublishedCatalogSort;
  return storefrontCatalogReturnHref(locale, new URLSearchParams({
    ...(categoryId ? { category_id: categoryId } : {}),
    sort_by: sortBy,
    sort_direction: sortDirection,
  }).toString());
}

export function catalogPageHref(path: string, query: CatalogQuery | URLSearchParams, page: number): string {
  const params = catalogQueryParams(query);
  if (page > 1) params.set("page", String(page));
  else params.delete("page");
  return catalogHref(path, params);
}

export interface CatalogRecoveryContext extends CatalogPriceRange {
  categoryId: string;
  view?: CatalogViewMode;
  perPage?: CatalogPageSize;
  brandSearch?: string;
  tagId?: string;
  brandId?: string;
  currencyCode?: string;
  sortBy: string;
  sortDirection: string;
}

function catalogRecoveryParams(context: CatalogRecoveryContext, search?: string) {
  let categoryId: string | undefined;
  try {
    if (context.categoryId) categoryId = parsePricingUuid(context.categoryId);
  } catch {
    // A malformed selection cannot provide the scope for a new catalog URL.
  }
  return storefrontCatalogContext({
    search,
    view: context.view,
    per_page: context.perPage === undefined ? undefined : String(context.perPage),
    brand_search: context.brandSearch,
    category_id: categoryId,
    tag_id: context.tagId,
    brand_id: context.brandId,
    min_price: context.minPrice,
    max_price: context.maxPrice,
    currency: context.currencyCode,
    sort_by: context.sortBy,
    sort_direction: context.sortDirection,
  });
}

/** Recover an empty filtered result without leaving its category or currency context. */
export function recoverEmptyCatalogHref(path: string, context: CatalogRecoveryContext): string {
  return catalogHref(path, catalogRecoveryParams(context));
}

/** Clear only search and pagination; the caller supplies the applied filter serialization. */
export function clearCatalogSearchHref(path: string, context: CatalogRecoveryContext, attributeFilters: string): string {
  return catalogAppliedAttributesHref(path, context, attributeFilters);
}

/** Drop both price bounds and pagination, leaving the explicit currency and other controls. */
export function clearCatalogPriceHref(path: string, context: CatalogRecoveryContext, attributeFilters: string, search?: string): string {
  return catalogAppliedAttributesHref(path, { ...context, minPrice: undefined, maxPrice: undefined }, attributeFilters, search);
}

/** Keep clean scoped discovery controls; omit page to start a fresh result set. */
export function catalogNavigationParams(context: CatalogRecoveryContext, attributeFilters: string, search?: string, page = 1): URLSearchParams {
  const params = catalogRecoveryParams(context, search);
  if (attributeFilters) params.set("attribute_filters", attributeFilters);
  const selectedPage = parseCatalogPage(String(page));
  if (selectedPage > 1) params.set("page", String(selectedPage));
  return params;
}

export function catalogAppliedAttributesHref(path: string, context: CatalogRecoveryContext, attributeFilters: string, search?: string, page = 1): string {
  return catalogHref(path, catalogNavigationParams(context, attributeFilters, search, page));
}

// Clearing discovery controls must not discard currency or other unrelated route context.
export function resetCatalogFilters(path: string, query: CatalogQuery | URLSearchParams): string {
  const params = catalogQueryParams(query);
  for (const key of [
    "search", "category_id", "tag_id", "brand_id", "sort_by", "sort_direction", "attribute_filters", "min_price", "max_price", "page",
  ]) {
    params.delete(key);
  }
  return catalogHref(path, params);
}

/** Trust numbered jumps only if the owner total agrees with this nonempty slice. */
export function verifiedCatalogLastPage(
  page: number,
  perPage: number,
  total: number,
  hasNext: boolean,
  itemCount: number,
): number | null {
  if (![page, perPage, total, itemCount].every(Number.isSafeInteger) ||
      page < 1 || perPage < 1 || total < 1 || itemCount < 1) return null;

  const last = Math.ceil(total / perPage);
  if (last > MAX_CATALOG_PAGE || page > last || hasNext !== (page < last)) return null;
  const offset = (page - 1) * perPage;
  return itemCount === Math.min(perPage, total - offset) ? last : null;
}

/** Use the owner continuation bit when the total cannot prove a last page. */
export function standaloneCatalogPageTargets(page: number, hasNext: boolean, empty: boolean) {
  if (!Number.isInteger(page) || page < 1 || page > MAX_CATALOG_PAGE)
    return { previous: null, next: null };
  return {
    previous: page > 1 ? (empty ? 1 : page - 1) : null,
    next: !empty && hasNext && page < MAX_CATALOG_PAGE ? page + 1 : null,
  };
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
