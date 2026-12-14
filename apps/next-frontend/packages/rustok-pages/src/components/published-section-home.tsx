/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { ReactNode } from "react";
import { fetchEnabledModules } from "@/shared/api/modules";
import { getRequestCspNonce } from "@/shared/security/nonce";
import { fetchPublishedSectionHome, type StorefrontSection } from "../api/pages";
import { PageBuilderContent } from "./page-builder-content";
import {
  SHOP_CATALOG_ATTRIBUTE, SHOP_CATALOG_MARKERS, SHOP_NEW_PRODUCT_SLOTS,
  type PublishedShopCatalogSlots, type ShopCatalogBlocks,
} from "./shop-catalog-slots";

const sectionModules: Record<StorefrontSection, readonly string[]> = {
  SHOP: ["commerce", "product"],
  BLOG: ["blog"],
  FORUM: ["forum"],
};

// Match canonical compiler tokens as a cheap prefilter, not DOM admission.
// Keep both blocks available when an older combined marker might be needed;
// the browser decides whether real empty dedicated markers supersede it.
function catalogSlots(html: string, locale: string, content: ShopCatalogBlocks): PublishedShopCatalogSlots | null {
  if (!html.includes(SHOP_CATALOG_ATTRIBUTE)) return null;
  const markup = html.replace(/<!--[\s\S]*?(?:-->|$)/g, "");
  const has = (value: string) => markup.includes(`${SHOP_CATALOG_ATTRIBUTE}="${value}"`);
  const allowCombined = has(SHOP_CATALOG_MARKERS.combined);
  const categories = allowCombined || has(SHOP_CATALOG_MARKERS.categories) ? content.categories : null;
  const candidates = SHOP_NEW_PRODUCT_SLOTS.filter(({ marker, count }) =>
    has(marker) || (allowCombined && count === 8),
  );
  const largest = candidates.at(-1)?.count;
  const newProducts: PublishedShopCatalogSlots["newProducts"] = {};
  if (largest && content.newProducts) {
    for (const { count } of candidates) newProducts[count] = content.newProducts(count, largest);
  }
  return categories || Object.keys(newProducts).length
    ? { locale, allowCombined, categories, newProducts }
    : null;
}

/** Optional Pages-owned publication for an admitted module's base overview. */
export async function PublishedSectionHome({
  section,
  locale,
  tenantSlug,
  fallback = null,
  unavailable = null,
  shopCatalog = null,
}: {
  section: StorefrontSection;
  locale: string;
  tenantSlug: string | null;
  fallback?: ReactNode;
  unavailable?: ReactNode;
  /** Live Product content, interpreted only by a published SHOP assignment. */
  shopCatalog?: ShopCatalogBlocks | null;
}) {
  if (!tenantSlug) return unavailable;
  try {
    const enabled = await fetchEnabledModules(tenantSlug);
    if (!sectionModules[section].every((slug) => enabled.includes(slug))) return null;
    if (!enabled.includes("pages")) return fallback;
    const landing = await fetchPublishedSectionHome(section, locale, tenantSlug);
    if (!landing?.html.trim()) return fallback;
    const nonce = await getRequestCspNonce();
    return (
      <PageBuilderContent
        key={section === "SHOP" ? landing.artifactHash : undefined}
        html={landing.html}
        css={landing.css}
        contentLocale={landing.locale}
        nonce={nonce}
        shopCatalog={section === "SHOP" && shopCatalog
          ? catalogSlots(landing.html, locale, shopCatalog)
          : null}
      />
    );
  } catch {
    return unavailable;
  }
}
