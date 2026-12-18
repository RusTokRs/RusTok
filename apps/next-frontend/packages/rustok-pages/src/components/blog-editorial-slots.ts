import type { ReactNode } from "react";

// Published artifact wire markers; mirrored by the canonical Rust slot contract.
export const BLOG_EDITORIAL_ATTRIBUTE = "data-rustok-blog-editorial";
export const BLOG_EDITORIAL_SLOTS = ["featured-v1", "categories-v1", "latest-v1"] as const;
export type BlogEditorialSlot = (typeof BLOG_EDITORIAL_SLOTS)[number];

export function isBlogEditorialSlot(value: string | null): value is BlogEditorialSlot {
  return BLOG_EDITORIAL_SLOTS.some((slot) => slot === value);
}

export type BlogEditorialContent = Partial<Record<BlogEditorialSlot, ReactNode>>;
export type BlogEditorialRenderer = (slots: BlogEditorialSlot[]) => BlogEditorialContent;
