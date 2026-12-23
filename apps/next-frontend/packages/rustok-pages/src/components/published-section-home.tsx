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
import { readForumWorkspacePlan } from "./forum-workspace-marker";
import { readBlogEditorialPlan } from "./blog-editorial-marker-plan";
import type { BlogEditorialRenderer } from "./blog-editorial-slots";
import { readShopCatalogPlan } from "./shop-catalog-marker-plan";
import type { PublishedShopCatalogSlots, ShopCatalogBlocks } from "./shop-catalog-slots";

const sectionModules: Record<StorefrontSection, readonly string[]> = {
  SHOP: ["commerce", "product"],
  BLOG: ["blog"],
  FORUM: ["forum"],
  FORUM_CATEGORY: ["forum"],
  FORUM_TOPIC: ["forum"],
};

function catalogSlots(markup: string, locale: string, content: ShopCatalogBlocks): PublishedShopCatalogSlots | null {
  const plan = readShopCatalogPlan(markup);
  const allowCombined = !plan.categories && !plan.arrivals && plan.combined;
  const categories = (plan.categories || allowCombined) ? content.categories : null;
  const arrival = plan.arrivals;
  const productPlan = arrival ?? (allowCombined ? { count: 8 as const, categoryId: null } : null);
  const newProducts = productPlan && content.newProducts?.(productPlan);
  return categories || newProducts ? { locale, allowCombined, categories, newProducts, arrival } : null;
}

/** Optional Pages-owned publication for an admitted module's base overview. */
export async function PublishedSectionHome({
  section,
  locale,
  tenantSlug,
  fallback = null,
  unavailable = null,
  shopCatalog = null,
  blogEditorial = null,
  forumWorkspace = null,
}: {
  section: StorefrontSection;
  locale: string;
  tenantSlug: string | null;
  fallback?: ReactNode;
  unavailable?: ReactNode;
  /** Live Product content, interpreted only by a published SHOP assignment. */
  shopCatalog?: ShopCatalogBlocks | null;
  blogEditorial?: BlogEditorialRenderer | null;
  /** Already route-admitted Forum content, never selected by artifact props. */
  forumWorkspace?: ReactNode;
}) {
  const forum = section === "FORUM" || section === "FORUM_CATEGORY" || section === "FORUM_TOPIC";
  const workspace = forum ? forumWorkspace : null;
  if (!tenantSlug) return workspace ?? unavailable;
  try {
    const enabled = await fetchEnabledModules(tenantSlug);
    if (!sectionModules[section].every((slug) => enabled.includes(slug))) return null;
    if (!enabled.includes("pages")) return workspace ?? fallback;
    const landing = await fetchPublishedSectionHome(section, locale, tenantSlug);
    if (!landing?.html.trim()) return workspace ?? fallback;
    const nonce = await getRequestCspNonce();
    const blogPlan = section === "BLOG" && blogEditorial ? readBlogEditorialPlan(landing.html) : null;
    const editorial = blogPlan?.slots.length ? blogEditorial?.(blogPlan) ?? null : null;
    const plan = workspace ? readForumWorkspacePlan(landing.html) : null;
    const allowForumParts = section === "FORUM" || section === "FORUM_CATEGORY";
    const allowForumThreadParts = section === "FORUM_TOPIC";
    const placedForum = plan && (plan.workspace || ((allowForumParts || allowForumThreadParts) && plan.breadcrumbs) || (allowForumParts && (plan.categories || plan.topics)) ||
      (allowForumThreadParts && (plan.opening || plan.replies || plan.outline || plan.tags || plan.composer || plan.actions))) ? workspace : null;
    const content = (
      <PageBuilderContent
        key={section === "SHOP" || editorial || placedForum ? landing.artifactHash : undefined}
        html={landing.html}
        css={landing.css}
        contentLocale={landing.locale}
        nonce={nonce}
        blogEditorial={editorial}
        forumWorkspace={placedForum ? <div lang={locale}>{placedForum}</div> : null}
        allowForumParts={allowForumParts}
        allowForumThreadParts={allowForumThreadParts}
        className={editorial ? "mx-auto max-w-7xl px-4 py-10 sm:px-6 lg:px-8" : undefined}
        shopCatalog={section === "SHOP" && shopCatalog
          ? catalogSlots(landing.html, locale, shopCatalog)
          : null}
      />
    );
    if (editorial) return <main>{content}</main>;
    if (workspace) return <>{content}{placedForum ? null : workspace}</>;
    return blogEditorial ? <>{content}{fallback}</> : content;
  } catch {
    return workspace ?? unavailable;
  }
}
