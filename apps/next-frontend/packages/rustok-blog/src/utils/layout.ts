/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { BlogEditorialFeed } from "../api/posts";

export const BLOG_LISTING_LAYOUTS = ['grid', 'compact', 'sidebar-left', 'sidebar-right'] as const;
export const BLOG_ARTICLE_LAYOUTS = ['article', 'feature', 'sidebar'] as const;
export type BlogListingLayout = (typeof BLOG_LISTING_LAYOUTS)[number];
export type BlogArticleLayout = (typeof BLOG_ARTICLE_LAYOUTS)[number];

export function parseBlogListingLayout(value: unknown): BlogListingLayout {
  switch (value) {
    case 'compact':
    case 'sidebar-left':
    case 'sidebar-right':
      return value;
    default:
      return 'grid';
  }
}

export function parseBlogArticleLayout(value: unknown): BlogArticleLayout {
  return value === 'article' || value === 'feature' ? value : 'sidebar';
}

export function blogLayoutHref(
  base: string,
  state: Record<string, string | number | null | undefined>,
): string {
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(state)) {
    if (value != null && value !== '') params.set(key, String(value));
  }
  const query = params.toString();
  return query ? base + '?' + query : base;
}

export function blogArchiveHref(
  base: string,
  state: Record<string, string | number | null | undefined> & { view?: never } = {},
): string {
  return blogLayoutHref(base, { view: "archive", ...state });
}

export function blogCategoryArchiveHref(base: string, categoryId: string): string {
  return blogArchiveHref(base, { category: categoryId });
}

/** undefined is unscoped; null means a present but invalid saved category. */
export function blogSearchCategoryScope(value: string | undefined): string | null | undefined {
  if (value === undefined) return undefined;
  return value.length === 36 && /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(value)
    ? value.toLowerCase()
    : null;
}

/** An archive link must match the marker and an article admitted by the public feed. */
export function blogEditorialCategoryHref(
  base: string,
  categoryId: string | null,
  feed: BlogEditorialFeed | null,
): string | null {
  if (!categoryId || !feed) return null;
  const matches = feed.featured?.categoryId === categoryId
    || feed.latest.some((post) => post.categoryId === categoryId);
  return matches ? blogCategoryArchiveHref(base, categoryId) : null;
}

export type BlogEditorialFilteredArchive = { href: string; kind: "category" | "collection" };

/** The owner-selected latest cards confirm tagged links; the featured card does not. */
export function blogEditorialLatestArchive(
  base: string,
  categoryId: string | null,
  tag: string | undefined,
  feed: BlogEditorialFeed | null,
): BlogEditorialFilteredArchive | null {
  if (tag) {
    const confirmed = feed?.latest.some((post) => categoryId === null || post.categoryId === categoryId);
    return confirmed ? { href: blogArchiveHref(base, { category: categoryId, tag }), kind: "collection" } : null;
  }
  const categoryArchive = blogEditorialCategoryHref(base, categoryId, feed);
  return categoryArchive ? { href: categoryArchive, kind: "category" } : null;
}
