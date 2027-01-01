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
import { landingStylesheetDescriptor } from "./landing-stylesheet-reference";
import { fetchPublishedCategoryLayout } from "../api/pages";
import { PageBuilderContent } from "./page-builder-content";

/** Mount only from a channel-admitted, verified Product category slot. */
export async function PublishedCategoryLayout({
  locale,
  tenantSlug,
}: {
  locale: string;
  tenantSlug: string | null;
}) {
  if (!tenantSlug) return null;
  try {
    const enabled = await fetchEnabledModules(tenantSlug);
    if (!["pages", "product", "commerce"].every((slug) => enabled.includes(slug))) return null;
    const landing = await fetchPublishedCategoryLayout(locale, tenantSlug);
    if (!landing) return null;
    return (
      <PageBuilderContent
        html={landing.html}
        stylesheet={landingStylesheetDescriptor({ kind: "category" }, locale, landing)}
        contentLocale={landing.locale}
      />
    );
  } catch {
    // Optional decoration cannot make the Product catalog unavailable.
    return null;
  }
}
