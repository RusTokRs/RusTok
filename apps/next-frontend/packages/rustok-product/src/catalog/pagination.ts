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

export function catalogPageHref(
  path: string,
  query: Record<string, string | string[] | undefined>,
  page: number,
): string {
  const params = new URLSearchParams();
  for (const [key, raw] of Object.entries(query)) {
    if (key === "page" || raw === undefined) continue;
    for (const value of typeof raw === "string" ? [raw] : raw)
      params.append(key, value);
  }
  if (page > 1) params.set("page", String(page));
  const search = params.toString();
  return search ? `${path}?${search}` : path;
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
