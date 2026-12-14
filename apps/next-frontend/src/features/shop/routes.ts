/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { cache } from "react";
import { locales } from "@/i18n-config";
import { storefrontGraphql } from "@/shared/lib/graphql.server";

export const DEFAULT_SHOP_SEGMENT = "shop";

const SHOP_ROUTES_QUERY = `
  query StorefrontShopRoutes {
    storefrontShopRoutes { locale segment }
  }
`;

/** Only an already canonical path segment can match a public owner route. */
export function isShopSegment(value: unknown): value is string {
  return typeof value === "string" && value.length <= 63 && value === value.trim() &&
    /^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(value);
}

export function readShopRoutes(response: {
  data?: { storefrontShopRoutes?: unknown };
  errors?: readonly unknown[];
}): ReadonlyMap<string, string> {
  const rows = response.data?.storefrontShopRoutes;
  if (response.errors?.length || !Array.isArray(rows)) {
    throw new Error("Storefront shop routes are unavailable.");
  }
  const routes = new Map<string, string>();
  for (const row of rows) {
    if (!row || typeof row.locale !== "string" ||
        !/^[A-Za-z]{2,8}(?:-[A-Za-z0-9]{1,8})*$/.test(row.locale) ||
        !isShopSegment(row.segment) || routes.has(row.locale)) {
      throw new Error("Invalid storefront shop route projection.");
    }
    routes.set(row.locale, row.segment);
  }
  // The tenant may expose a locale that this Next shell does not serve.
  return new Map<string, string>(locales.flatMap((locale) => {
    const segment = routes.get(locale);
    return segment ? [[locale, segment] as const] : [];
  }));
}

const loadShopRoutes = cache(async (tenantSlug: string) =>
  readShopRoutes(await storefrontGraphql<{ storefrontShopRoutes?: unknown }>({
    query: SHOP_ROUTES_QUERY,
    tenant: tenantSlug,
  })),
);

export function shopHref(locale: string, segment: string): string {
  return "/" + encodeURIComponent(locale) + "/" + encodeURIComponent(segment);
}

export async function resolveShopRoute(
  tenantSlug: string | null,
  locale: string,
  requested: string,
) {
  if (!tenantSlug || !locales.some((supported) => supported === locale) ||
      !isShopSegment(requested)) return null;
  try {
    const routes = await loadShopRoutes(tenantSlug);
    const canonical = routes.get(locale);
    if (!canonical || (requested !== canonical && requested !== DEFAULT_SHOP_SEGMENT)) return null;
    return { canonical, href: shopHref(locale, canonical), routes };
  } catch {
    // A missing owner response cannot admit a tenant/channel or an alias.
    return null;
  }
}
