import type { ReactNode } from "react";

// Published artifact wire markers; mirrored by the canonical Rust slot contract.
export const BLOG_ARCHIVE_LABEL_ATTRIBUTE = "data-rustok-blog-archive-label";
export const BLOG_EDITORIAL_ATTRIBUTE = "data-rustok-blog-editorial";
export const BLOG_STORY_BYLINE_ATTRIBUTE = "data-rustok-blog-story-byline";
export const BLOG_STORY_EXCERPT_ATTRIBUTE = "data-rustok-blog-story-excerpt";
export const BLOG_SEARCH_CATEGORY_ATTRIBUTE = "data-rustok-blog-search-category";
export const BLOG_TAG_LIMIT_ATTRIBUTE = "data-rustok-blog-tag-limit";
export const BLOG_FEATURED_LAYOUT_ATTRIBUTE = "data-rustok-blog-featured-layout";
export const BLOG_FEATURED_SLUG_ATTRIBUTE = "data-rustok-blog-featured-slug";
export const BLOG_FEATURED_SOURCE_ATTRIBUTE = "data-rustok-blog-featured-source";
export const BLOG_CATEGORY_DEPTH_ATTRIBUTE = "data-rustok-blog-category-depth";
export const BLOG_CATEGORY_CONTENT_ATTRIBUTE = "data-rustok-blog-category-content";
export const BLOG_CATEGORY_LIMIT_ATTRIBUTE = "data-rustok-blog-category-limit";
export const BLOG_LATEST_TAG_ATTRIBUTE = "data-rustok-blog-latest-tag";
export const BLOG_LATEST_CATEGORY_ATTRIBUTE = "data-rustok-blog-latest-category";
export const BLOG_LATEST_LIMIT_ATTRIBUTE = "data-rustok-blog-latest-limit";
export const BLOG_LATEST_LAYOUT_ATTRIBUTE = "data-rustok-blog-latest-layout";
export const BLOG_EDITORIAL_SLOTS = ["featured-v1", "categories-v1", "latest-v1", "search-v1", "rss-v1", "tags-v1", "archive-v1"] as const;
export type BlogEditorialSlot = (typeof BLOG_EDITORIAL_SLOTS)[number];
export type BlogStoryByline = "both" | "author" | "date" | "hidden";
export type BlogStorySlot = "featured-v1" | "latest-v1";

/** Mirror the canonical Rust contract; maxlength counts UTF-16 code units. */
export function readBlogArchiveLabel(value: string | null): string | undefined {
  const label = value?.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
  return label && label.length <= 80 && !/\p{Cc}/u.test(label) ? label : undefined;
}

export function readBlogStoryByline(value: string | null): BlogStoryByline {
  return value === "author" || value === "date" || value === "hidden" ? value : "both";
}

export function isBlogEditorialSlot(value: string | null): value is BlogEditorialSlot {
  return BLOG_EDITORIAL_SLOTS.some((slot) => slot === value);
}

export type BlogEditorialContent = Partial<Record<BlogEditorialSlot, ReactNode>>;
export interface BlogEditorialPlan {
  slots: BlogEditorialSlot[];
  latestLimit: number | null;
  latestList: boolean;
  latestCategoryId: string | null;
  latestTag?: string;
  searchCategoryId?: string;
  archiveLabel?: string;
  rootCategoriesOnly: boolean;
  categoryLimit?: 3 | 6 | 9;
  publishedCategoriesOnly?: true;
  featuredPinnedOnly: boolean;
  featuredWide: boolean;
  featuredSlug: string | null;
  storyBylines: Partial<Record<BlogStorySlot, BlogStoryByline>>;
  hiddenExcerpts?: BlogStorySlot[];
  tagLimit?: 4 | 8;
}
export type BlogEditorialRenderer = (plan: BlogEditorialPlan) => BlogEditorialContent;

/** Match the bounded Rust contract; old and unknown attributes mean automatic. */
export function readBlogLatestLimit(value: string | null): number | null {
  return value !== null && value.length === 1 && /^[1-5]$/.test(value) ? Number(value) : null;
}
