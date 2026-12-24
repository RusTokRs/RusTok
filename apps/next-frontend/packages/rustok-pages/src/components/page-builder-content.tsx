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

/**
 * Host-owned containment for the landing wrapper. It used to be a JSX `style`
 * attribute, which a nonce-only `style-src-attr 'none'` policy drops. Moving it
 * into the nonce-bearing stylesheet keeps the landing isolated under strict CSP
 * without weakening the policy for inline attributes.
 */
const LANDING_CONTAINMENT_CSS =
  ".fly-page-container{isolation:isolate;contain:style layout}";
const LANDING_CAPABILITY_CSS =
  ".fly-page-body [data-fly-host-product-disabled],.fly-page-body [data-fly-host-cart-disabled]{display:none!important}";

// Only the matching live category/topic H1 can suppress its static fallback.
// On ordinary Pages, Forum index, or before the live heading arrives, keep it.
const FORUM_HEADING_CSS =
  "[data-rustok-forum-layout-host]:has(h1[data-rustok-forum-live-heading=category-v1]) > div > .fly-page-container > [data-fly-page-body] h1[data-rustok-forum-heading-fallback=category-v1]," +
  "[data-rustok-forum-layout-host]:has(h1[data-rustok-forum-live-heading=topic-v1]) > div > .fly-page-container > [data-fly-page-body] h1[data-rustok-forum-heading-fallback=topic-v1]{display:none!important}";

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
  const landingCss = `${LANDING_CONTAINMENT_CSS}\n${scopedCss}\n${LANDING_CAPABILITY_CSS}\n${FORUM_HEADING_CSS}`;

  return (
    <div className={`fly-page-container ${className}`}>
      <PublishedLandingStyles css={landingCss} requestNonce={nonce} />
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
