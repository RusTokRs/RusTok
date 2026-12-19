import { defaultTreeAdapter, html, parseFragment, type DefaultTreeAdapterTypes } from "parse5";
import {
  BLOG_ARCHIVE_LABEL_ATTRIBUTE, BLOG_CATEGORY_CONTENT_ATTRIBUTE, BLOG_CATEGORY_DEPTH_ATTRIBUTE, BLOG_CATEGORY_LIMIT_ATTRIBUTE, BLOG_EDITORIAL_ATTRIBUTE, BLOG_FEATURED_LAYOUT_ATTRIBUTE, BLOG_FEATURED_SLUG_ATTRIBUTE, BLOG_FEATURED_SOURCE_ATTRIBUTE, BLOG_LATEST_CATEGORY_ATTRIBUTE, BLOG_LATEST_LAYOUT_ATTRIBUTE, BLOG_LATEST_LIMIT_ATTRIBUTE, BLOG_LATEST_TAG_ATTRIBUTE, BLOG_SEARCH_CATEGORY_ATTRIBUTE, BLOG_STORY_BYLINE_ATTRIBUTE, BLOG_STORY_EXCERPT_ATTRIBUTE, BLOG_TAG_LIMIT_ATTRIBUTE, isBlogEditorialSlot,
  readBlogArchiveLabel, readBlogLatestLimit, readBlogStoryByline, type BlogEditorialPlan, type BlogEditorialSlot, type BlogStorySlot,
} from "./blog-editorial-slots.ts";

export function readBlogEditorialPlan(markup: string): BlogEditorialPlan {
  if (!markup.toLowerCase().includes(BLOG_EDITORIAL_ATTRIBUTE)) return { slots: [], latestLimit: null, latestList: false, latestCategoryId: null, rootCategoriesOnly: false, featuredPinnedOnly: false, featuredWide: false, featuredSlug: null, storyBylines: {} };
  const context = defaultTreeAdapter.createElement("div", html.NS.HTML, []);
  const fragment = parseFragment(context, markup, { scriptingEnabled: true });
  const slots = new Set<BlogEditorialSlot>();
  let latestLimit: number | null = null;
  let latestList = false;
  let latestCategoryId: string | null = null;
  let latestTag: string | undefined;
  let searchCategoryId: string | undefined;
  let archiveLabel: string | undefined;
  let rootCategoriesOnly = false;
  let categoryLimit: BlogEditorialPlan["categoryLimit"];
  let tagLimit: BlogEditorialPlan["tagLimit"];
  let publishedCategoriesOnly: BlogEditorialPlan["publishedCategoriesOnly"];
  let featuredPinnedOnly = false;
  let featuredWide = false;
  let featuredSlug: string | null = null;
  const storyBylines: BlogEditorialPlan["storyBylines"] = {};
  const hiddenExcerpts: BlogStorySlot[] = [];
  const pending: DefaultTreeAdapterTypes.ChildNode[] = [...fragment.childNodes].reverse();
  while (pending.length) {
    const node = pending.pop();
    if (!node || !defaultTreeAdapter.isElementNode(node)) continue;
    const attr = (key: string) => node.attrs.find((a) => !a.namespace && a.name === key)?.value ?? null;
    if (node.tagName === "template" || attr("data-fly-page-body") !== null ||
        attr("data-rustok-page-builder-storefront") !== null) continue;
    const marker = attr(BLOG_EDITORIAL_ATTRIBUTE);
    if (node.namespaceURI === html.NS.HTML && node.tagName === "div" && isBlogEditorialSlot(marker) && !slots.has(marker) &&
        node.childNodes.every((child) => defaultTreeAdapter.isCommentNode(child) ||
          (defaultTreeAdapter.isTextNode(child) && !child.value.trim()))) {
      slots.add(marker);
      if (marker === "featured-v1" || marker === "latest-v1") {
        const byline = readBlogStoryByline(attr(BLOG_STORY_BYLINE_ATTRIBUTE));
        if (byline !== "both") storyBylines[marker] = byline;
        if (attr(BLOG_STORY_EXCERPT_ATTRIBUTE) === "hide") hiddenExcerpts.push(marker);
      }
      if (marker === "featured-v1") {
        featuredPinnedOnly = attr(BLOG_FEATURED_SOURCE_ATTRIBUTE) === "pinned";
        featuredWide = attr(BLOG_FEATURED_LAYOUT_ATTRIBUTE) === "wide";
        featuredSlug = attr(BLOG_FEATURED_SLUG_ATTRIBUTE)?.trim() || null;
      }
      if (marker === "latest-v1") {
        latestLimit = readBlogLatestLimit(attr(BLOG_LATEST_LIMIT_ATTRIBUTE));
        latestList = attr(BLOG_LATEST_LAYOUT_ATTRIBUTE) === "list";
        latestCategoryId = attr(BLOG_LATEST_CATEGORY_ATTRIBUTE)?.trim() || null;
        latestTag = attr(BLOG_LATEST_TAG_ATTRIBUTE)?.trim() || undefined;
      }
      if (marker === "search-v1") {
        searchCategoryId = attr(BLOG_SEARCH_CATEGORY_ATTRIBUTE)?.trim();
      }
      if (marker === "archive-v1") archiveLabel = readBlogArchiveLabel(attr(BLOG_ARCHIVE_LABEL_ATTRIBUTE));
      if (marker === "tags-v1") {
        const raw = attr(BLOG_TAG_LIMIT_ATTRIBUTE);
        if (raw === "4") tagLimit = 4;
        if (raw === "8") tagLimit = 8;
      }
      if (marker === "categories-v1") {
        rootCategoriesOnly = attr(BLOG_CATEGORY_DEPTH_ATTRIBUTE) === "roots";
        if (attr(BLOG_CATEGORY_CONTENT_ATTRIBUTE) === "published") publishedCategoriesOnly = true;
        switch (attr(BLOG_CATEGORY_LIMIT_ATTRIBUTE)) {
          case "3": categoryLimit = 3; break;
          case "6": categoryLimit = 6; break;
          case "9": categoryLimit = 9; break;
        }
      }
    }
    for (let i = node.childNodes.length - 1; i >= 0; i--) pending.push(node.childNodes[i]);
  }
  return { slots: [...slots], latestLimit, latestList, latestCategoryId, rootCategoriesOnly, featuredPinnedOnly, featuredWide, featuredSlug, storyBylines,
    ...(searchCategoryId === undefined ? {} : { searchCategoryId }),
    ...(archiveLabel === undefined ? {} : { archiveLabel }),
    ...(latestTag === undefined ? {} : { latestTag }),
    ...(hiddenExcerpts.length ? { hiddenExcerpts } : {}),
    ...(categoryLimit === undefined ? {} : { categoryLimit }),
    ...(tagLimit === undefined ? {} : { tagLimit }),
    ...(publishedCategoriesOnly ? { publishedCategoriesOnly } : {}),
  };
}
