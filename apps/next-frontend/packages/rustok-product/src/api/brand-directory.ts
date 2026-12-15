/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { storefrontGraphql } from "@/shared/lib/graphql.server";
import { parseCatalogBrandId } from "../catalog/pagination";

interface BrandEntry { id: string; name: string }

export async function fetchStorefrontCatalogBrands(locale: string, tenantSlug: string | null, search: string) {
  const response = await storefrontGraphql<{ storefrontCatalogBrands: { entries: BrandEntry[]; hasMore: boolean } | null }>({
    query: `query StorefrontCatalogBrands($locale: String, $search: String) {
      storefrontCatalogBrands(locale: $locale, search: $search) { entries { id name } hasMore }
    }`,
    variables: { locale, search: search || undefined },
    tenant: tenantSlug ?? undefined,
  });
  if (response.errors?.length) throw new Error("Brand directory unavailable");
  const directory = response.data?.storefrontCatalogBrands;
  if (directory === null) return null;
  if (!directory || !Array.isArray(directory.entries) || directory.entries.length > 24 ||
      typeof directory.hasMore !== "boolean") throw new Error("Invalid Brand directory");
  const rows = new Map<string, BrandEntry | null>();
  for (const entry of directory.entries) {
    const id = parseCatalogBrandId(entry?.id);
    if (!id) continue;
    const name = typeof entry.name === "string" ? entry.name.trim() : "";
    rows.set(id, name && !rows.has(id) ? { id, name } : null);
  }
  return { entries: Array.from(rows.values()).filter((row) => row !== null), hasMore: directory.hasMore };
}
