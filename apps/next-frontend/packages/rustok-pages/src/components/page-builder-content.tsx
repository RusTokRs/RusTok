/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { PublishedShopCatalogSlots } from "./shop-catalog-slots";
import { PublishedShopCatalogPortal } from "./published-shop-catalog-portal";
import type { BlogEditorialContent } from "./blog-editorial-slots";
import { PublishedBlogEditorialPortal } from "./published-blog-editorial-portal";
import { FlyActionBridge } from "./fly-action-bridge";
import type { LandingStylesheetRequest } from "./landing-stylesheet-reference";
import { PublishedLandingFrame } from "./published-landing-frame";

export { scopeLandingCss } from "./css-scope";

export interface PageBuilderContentProps {
  html: string;
  stylesheet: LandingStylesheetRequest | null;
  /** Locale of the rendered content, which can differ from the shell locale. */
  contentLocale?: string;
  className?: string;
  /** Optional host-provided Product content for the published Shop artifact. */
  shopCatalog?: PublishedShopCatalogSlots | null;
  blogEditorial?: BlogEditorialContent | null;
}

export function PageBuilderContent({
  html,
  stylesheet,
  contentLocale,
  className = "",
  shopCatalog,
  blogEditorial,
}: PageBuilderContentProps) {
  return (
    <PublishedLandingFrame stylesheet={stylesheet} className={className}>
      <div
        className="fly-page-body"
        data-fly-page-body="true"
        lang={contentLocale}
        dangerouslySetInnerHTML={{ __html: html }}
      />
      {blogEditorial ? <PublishedBlogEditorialPortal sections={blogEditorial} /> : null}
      {shopCatalog ? (
        <PublishedShopCatalogPortal {...shopCatalog} />
      ) : null}
      <FlyActionBridge />
    </PublishedLandingFrame>
  );
}
