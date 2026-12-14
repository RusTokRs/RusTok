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

const sectionModules: Record<StorefrontSection, readonly string[]> = {
  SHOP: ["commerce", "product"],
  BLOG: ["blog"],
  FORUM: ["forum"],
};

// Match the canonical compiler token as a cheap prefilter only. The
// portal verifies the actual empty div inside this exact artifact's DOM.
function mayContainShopCatalog(html: string): boolean {
  return html.includes('data-rustok-shop-catalog="v1"');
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
  shopCatalog?: ReactNode;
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
        shopCatalog={section === "SHOP" && shopCatalog && mayContainShopCatalog(landing.html)
          ? { content: shopCatalog, locale }
          : null}
      />
    );
  } catch {
    return unavailable;
  }
}
