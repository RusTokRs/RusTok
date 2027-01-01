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
import { scopeLandingCss } from "./css-scope";
import { PublishedLandingStyles } from "./published-landing-styles";

export { scopeLandingCss };

export interface PageBuilderContentProps {
  html: string;
  css: string;
  /** Locale of the rendered content, which can differ from the shell locale. */
  contentLocale?: string;
  className?: string;
  /** Request-local CSP nonce issued by the storefront proxy. */
  nonce?: string;
  /** Optional host-provided Product content for the published Shop artifact. */
  shopCatalog?: PublishedShopCatalogSlots | null;
  blogEditorial?: BlogEditorialContent | null;
}

export function PageBuilderContent({
  html,
  css,
  contentLocale,
  className = "",
  nonce,
  shopCatalog,
  blogEditorial,
}: PageBuilderContentProps) {
  // Pure derivation: this component is rendered as a Server Component on the
  // published page, where client hooks are unavailable. It is cheap enough to
  // compute once per request and stays deterministic across SSR and hydration.
  const scopedCss = scopeLandingCss(css, ".fly-page-container");

  return (
    <div className={`fly-page-container ${className}`}>
      {scopedCss ? <PublishedLandingStyles css={scopedCss} requestNonce={nonce} /> : null}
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
    </div>
  );
}
