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
import { PublishedForumWorkspacePortal } from "./published-forum-workspace-portal";
import type { PublishedShopCatalogSlots } from "./shop-catalog-slots";
import { PublishedShopCatalogPortal } from "./published-shop-catalog-portal";
import type { BlogEditorialContent } from "./blog-editorial-slots";
import { PublishedBlogEditorialPortal } from "./published-blog-editorial-portal";
import { FlyActionBridge } from "./fly-action-bridge";
import { scopeLandingCss } from "./css-scope";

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
  forumWorkspace?: ReactNode;
  allowForumParts?: boolean;
  allowForumThreadParts?: boolean;
}

export function PageBuilderContent({
  html,
  css,
  contentLocale,
  className = "",
  nonce,
  shopCatalog,
  blogEditorial,
  forumWorkspace,
  allowForumParts,
  allowForumThreadParts,
}: PageBuilderContentProps) {
  // Pure derivation: this component is rendered as a Server Component on the
  // published page, where client hooks are unavailable. It is cheap enough to
  // compute once per request and stays deterministic across SSR and hydration.
  const scopedCss = scopeLandingCss(css, ".fly-page-container");
  const landingCss = `${LANDING_CONTAINMENT_CSS}\n${scopedCss}\n${LANDING_CAPABILITY_CSS}`;

  return (
    <div className={`fly-page-container ${className}`}>
      <style
        data-fly-landing-styles="true"
        nonce={nonce}
        dangerouslySetInnerHTML={{ __html: landingCss }}
      />
      <div
        className="fly-page-body"
        data-fly-page-body="true"
        lang={contentLocale}
        dangerouslySetInnerHTML={{ __html: html }}
      />
      {forumWorkspace ? <PublishedForumWorkspacePortal allowParts={allowForumParts} allowThreadParts={allowForumThreadParts}>{forumWorkspace}</PublishedForumWorkspacePortal> : null}
      {blogEditorial ? <PublishedBlogEditorialPortal sections={blogEditorial} /> : null}
      {shopCatalog ? (
        <PublishedShopCatalogPortal {...shopCatalog} />
      ) : null}
      <FlyActionBridge />
    </div>
  );
}
