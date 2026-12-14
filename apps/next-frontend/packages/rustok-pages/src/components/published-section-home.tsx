/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { fetchEnabledModules } from "@/shared/api/modules";
import { getRequestCspNonce } from "@/shared/security/nonce";
import { fetchPublishedSectionHome, type StorefrontSection } from "../api/pages";
import { PageBuilderContent } from "./page-builder-content";

const sectionModules: Record<StorefrontSection, readonly string[]> = {
  SHOP: ["commerce", "product"],
  BLOG: ["blog"],
  FORUM: ["forum"],
};

/** Optional Pages-owned publication for an admitted module's base overview. */
export async function PublishedSectionHome({
  section,
  locale,
  tenantSlug,
}: {
  section: StorefrontSection;
  locale: string;
  tenantSlug: string | null;
}) {
  if (!tenantSlug) return null;
  try {
    const enabled = await fetchEnabledModules(tenantSlug);
    if (!enabled.includes("pages") || !sectionModules[section].every((slug) => enabled.includes(slug))) {
      return null;
    }
    const landing = await fetchPublishedSectionHome(section, locale, tenantSlug);
    if (!landing) return null;
    const nonce = await getRequestCspNonce();
    return (
      <PageBuilderContent
        html={landing.html}
        css={landing.css}
        contentLocale={landing.locale}
        nonce={nonce}
      />
    );
  } catch {
    return null;
  }
}
