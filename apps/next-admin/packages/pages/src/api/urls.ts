/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

export type PageStatus = 'draft' | 'published' | 'archived';

/**
 * Deep link into the Rust (FFA/Leptos) page-builder editor for one page.
 */
export function builderUrlForPage(
  builderBaseUrl: string,
  pageId: string,
  documentLocale?: string | null
): string {
  const base = builderBaseUrl.replace(/\/+$/, '');
  const query = new URLSearchParams({ page_id: pageId });
  if (documentLocale) query.set('pages_document_locale', documentLocale);
  return `${base}/modules/pages?${query.toString()}`;
}

/** Opens the one Fly editor owner in a separate tab, at an observed tenant revision. */
export function builderUrlForStarter(
  builderBaseUrl: string,
  key: string,
  revision: string
): string {
  const base = builderBaseUrl.replace(/\/+$/, '');
  const query = new URLSearchParams({
    pages_starter_key: key,
    pages_starter_revision: revision
  });
  return `${base}/modules/pages?${query.toString()}`;
}

/** Restore a saved Fly draft independently of the original catalog row. */
export function builderUrlForStarterRecovery(builderBaseUrl: string): string {
  const base = builderBaseUrl.replace(/\/+$/, '');
  return `${base}/modules/pages?pages_starter_recovery=1`;
}

/** Opens the owner admin's read-only publication comparison for an exact layout and locale. */
export function builderUrlForLayoutUsage(
  builderBaseUrl: string,
  key: string,
  locale: string
): string {
  const base = builderBaseUrl.replace(/\/+$/, '');
  const query = new URLSearchParams({
    pages_layout_usage_key: key,
    pages_layout_usage_locale: locale
  });
  return `${base}/modules/pages?${query.toString()}#layout-published-usage`;
}

/** Open the native Pages layout assignment form without unmounting the source editor. */
export function builderUrlForLayoutAssignment(
  builderBaseUrl: string,
  pageId: string,
  uiLocale: string
): string {
  const base = builderBaseUrl.replace(/\/+$/, '');
  const query = new URLSearchParams({ ui_locale: uiLocale });
  return `${base}/api/admin/pages/${encodeURIComponent(pageId)}/layout-assignment?${query.toString()}`;
}

/**
 * Storefront URL of a published page.
 *
 * The storefront renders the published landing only, so a page that is not
 * published has no storefront URL: `null`. The working copy is previewed in the
 * builder, never on the storefront.
 */
export function storefrontUrlForPage(
  storefrontBaseUrl: string,
  slug: string,
  locale = 'en',
  status: PageStatus = 'published'
): string | null {
  if (status !== 'published') {
    return null;
  }
  const base = storefrontBaseUrl.replace(/\/+$/, '');
  const cleanSlug = slug.replace(/^\/+/, '');
  return `${base}/${encodeURIComponent(locale)}/pages/${encodeURIComponent(cleanSlug)}`;
}
