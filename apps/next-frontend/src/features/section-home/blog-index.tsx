/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { Metadata } from "next";
import { cache, Suspense } from "react";
import { PublishedSectionHome } from "@rustok/pages-frontend";
import { storefrontGraphql } from "@/shared/lib/graphql.server";
import {
  getStorefrontTenantId,
  getStorefrontTenantSlug,
} from "@/shared/api/modules";
import { buildRequestSeoMetadata } from "@/shared/seo/request-site.server";
import { resolveSeoPageContextForRoute } from "@/shared/seo/runtime";
import {
  fetchPublishedPosts,
  searchPublishedPosts,
  fetchBlogCategories,
  fetchBlogCategoryDirectory,
  fetchBlogEditorialFeed,
  fetchBlogTags,
  type BlogListingView,
  BlogEditorialSearch,
  BlogEditorialArchive,
  BlogEditorialRss,
  BlogEditorialTags,
  fetchBlogTagDirectory,
  blogFeedHref,
  BlogEditorialSection,
  type BlogPostSummary,
  parseSearchPage,
  parseBlogListingLayout,
  blogArchiveHref,
} from "@rustok/blog-frontend";

import { sectionIndexHref, type SectionQuery } from "./routes";

export type BlogArchiveView = typeof BlogListingView;

export async function blogIndexMetadata(locale: string, segment: string, routes: ReadonlyMap<string, string>): Promise<Metadata> {
  const isRu = locale === "ru";
  const path = "/blog";
  const seoResolution = await resolveSeoPageContextForRoute({
    locale,
    route: path,
  });

  const metadata = await buildRequestSeoMetadata({
    locale,
    title: isRu ? "Блог и новости | RusToK" : "Blog & Articles | RusToK",
    description: isRu
      ? "Читайте последние статьи, руководства и новости нашего проекта."
      : "Discover our latest insights, development stories, and community updates.",
    path: "/" + segment,
    context: seoResolution.context,
  });

  return {
    ...metadata,
    ...(metadata.openGraph && { openGraph: { ...metadata.openGraph, url: sectionIndexHref(locale, segment) } }),
    alternates: {
      ...metadata.alternates,
      canonical: sectionIndexHref(locale, segment),
      languages: Object.fromEntries(Array.from(routes, ([language, path]) => [language, sectionIndexHref(language, path)])),
      types: {
        "application/rss+xml": blogFeedHref(locale),
      },
    },
  };
}

const loadEditorialFeed = cache(async (
  tenantSlug: string | null, locale: string, featuredPinnedOnly: boolean | null, featuredSlug: string | null, includeLatest: boolean, latestCategoryId: string | null, latestTag?: string,
) => {
  if (!tenantSlug) return null;
  return fetchBlogEditorialFeed(storefrontGraphql, tenantSlug, locale, featuredPinnedOnly, featuredSlug, includeLatest, latestCategoryId, latestTag)
    .catch(() => null);
});

const loadEditorialDirectory = cache(async (tenantSlug: string | null, locale: string, rootOnly: boolean, publishedOnly: boolean) => {
  if (!tenantSlug) return null;
  return fetchBlogCategoryDirectory(storefrontGraphql, tenantSlug, locale, rootOnly, publishedOnly).catch(() => null);
});

async function BlogEditorialTagData({ tenantSlug, locale, indexHref, limit }: {
  tenantSlug: string | null; locale: string; indexHref: string; limit: 4 | 8 | 12;
}) {
  const tags = tenantSlug
    ? await fetchBlogTagDirectory(storefrontGraphql, tenantSlug, locale).catch(() => null)
    : null;
  return <BlogEditorialTags tags={tags} indexHref={indexHref} limit={limit} />;
}

async function BlogEditorialSlotData({
  tenantSlug, rootCategoriesOnly, publishedCategoriesOnly, showFeatured, showLatest, latestCategoryId, latestTag, ...input
}: Omit<React.ComponentProps<typeof BlogEditorialSection>, "feed" | "directory"> & {
  tenantSlug: string | null;
  rootCategoriesOnly: boolean;
  publishedCategoriesOnly: boolean;
  showFeatured: boolean;
  showLatest: boolean;
}) {
  // Both story slots share the owner selection; the directory remains independent.
  if (input.section === "categories") {
    const directory = await loadEditorialDirectory(tenantSlug, input.locale, rootCategoriesOnly, publishedCategoriesOnly);
    return <BlogEditorialSection {...input} feed={null} directory={directory} latestCategoryId={null} />;
  }
  const feed = await loadEditorialFeed(
    tenantSlug, input.locale, showFeatured ? input.featuredPinnedOnly : null,
    showFeatured ? input.featuredSlug : null, showLatest, latestCategoryId, latestTag,
  );
  return <BlogEditorialSection {...input} feed={feed} directory={null} latestCategoryId={latestCategoryId} latestTag={latestTag} />;
}

async function BlogArchive({
  locale, indexHref, query, languageLinks, view: View,
}: {
  locale: string;
  indexHref: string;
  query: SectionQuery;
  languageLinks?: React.ReactNode;
  view: BlogArchiveView;
}) {
  const layout = parseBlogListingLayout(query.layout);
  const tenantSlug = getStorefrontTenantSlug();
  const tenantId = getStorefrontTenantId();

  const selectedTag = typeof query.tag === "string" ? query.tag.trim() : undefined;
  const selectedCategory = typeof query.category === "string" ? query.category.trim() : undefined;
  const searchQuery =
    typeof query.q === "string"
      ? query.q.trim()
      : typeof query.search === "string"
        ? query.search.trim()
        : undefined;

  const currentCursor =
    typeof query.after === "string" && query.after.trim() ? query.after.trim() : null;
  const pageSize = 9;

  // A full-text query uses Search's exact count and offset pagination.
  // The ordinary Blog feed retains its pinned-post keyset cursor, since
  // Search relevance offsets and Blog publication cursors are not interchangeable.
  const searchPage = parseSearchPage(query.page);
  let posts: BlogPostSummary[] = [];
  let nextCursor: string | null = null;
  let searchTotal = 0;
  if (searchQuery) {
      // Search resolves tenant identity exclusively from the trusted host,
      // so a separate client-supplied tenant UUID is neither needed nor safe.
      const found = await searchPublishedPosts(
        storefrontGraphql,
        tenantSlug,
        searchQuery,
        locale,
        searchPage,
        pageSize,
        selectedCategory,
        selectedTag,
      );
      posts = found.items;
      searchTotal = found.total;
  } else if (tenantId) {
      const listed = await fetchPublishedPosts(
        storefrontGraphql,
        tenantId,
        tenantSlug,
        currentCursor,
        pageSize,
        selectedTag,
        selectedCategory,
        locale,
      );
      posts = listed.items;
      nextCursor = listed.nextCursor;
  }

  const hasSidebar = layout !== "grid";
  const recentPosts = !hasSidebar || !tenantId
    ? []
    : !searchQuery && !selectedTag && !selectedCategory && !currentCursor
      ? posts.slice(0, 4)
      : await fetchPublishedPosts(storefrontGraphql, tenantId, tenantSlug, null, 4, undefined, undefined, locale)
          .then(({ items }) => items, () => null);

  const searchPageHref = (page: number) => {
    return blogArchiveHref(indexHref, {
      q: searchQuery,
      category: selectedCategory,
      tag: selectedTag,
      page: page > 1 ? page : undefined,
      layout: layout === "grid" ? undefined : layout,
    });
  };

  // Load categories directly from taxonomy/blog GraphQL
  let allCategories: Array<{ id: string; name: string }> = [];
  try {
    const fetchedCategories = await fetchBlogCategories(
      storefrontGraphql,
      tenantId,
      tenantSlug,
      locale,
    );
    if (fetchedCategories.length > 0) {
      allCategories = fetchedCategories.map((c) => ({ id: c.id, name: c.name }));
    }
  } catch {
    // fallback
  }

  // Taxonomy owns the complete tag dictionary; a post page is not a facet API.
  let allTags: string[] = [];
  try {
    allTags = await fetchBlogTags(storefrontGraphql, tenantId, tenantSlug, locale);
  } catch {
    // Keep the listing accessible if taxonomy is unavailable; this fallback is
    // explicitly limited to tags present on the fetched page.
    allTags = Array.from(new Set(posts.flatMap((p) => p.tags)));
  }
  // Categories likewise fall back to their currently loaded post labels.
  if (allCategories.length === 0) {
    const categoriesMap = new Map<string, string>();
    for (const p of posts) {
      if (p.categoryId && p.categoryName) {
        categoriesMap.set(p.categoryId, p.categoryName);
      }
    }
    allCategories = Array.from(categoriesMap.entries()).map(([id, name]) => ({ id, name }));
  }

  return (
    <View
      locale={locale}
      indexHref={indexHref}
      languageLinks={languageLinks}
      searchQuery={searchQuery}
      selectedCategory={selectedCategory}
      selectedTag={selectedTag}
      allCategories={allCategories}
      allTags={allTags}
      posts={posts}
      layout={layout}
      recentPosts={recentPosts}
      searchTotal={searchTotal}
      searchPage={searchPage}
      pageSize={pageSize}
      currentCursor={currentCursor}
      nextCursor={nextCursor}
      searchPageHref={searchPageHref}
    />
  );
}

export async function renderBlogIndex(
  locale: string,
  segment: string,
  query: SectionQuery,
  archiveView: BlogArchiveView,
  languageLinks?: React.ReactNode,
) {
  const indexHref = sectionIndexHref(locale, segment);
  const isBaseView = !["q", "search", "tag", "category", "after", "page", "view", "layout"]
    .some((key) => Object.hasOwn(query, key));

  const archive = <BlogArchive locale={locale} indexHref={indexHref} query={query} view={archiveView}
    languageLinks={isBaseView ? undefined : languageLinks} />;
  if (!isBaseView) return archive;

  const tenantSlug = getStorefrontTenantSlug();
  return (
    <>
      {languageLinks && <div className="mx-auto max-w-7xl px-4 pt-4">{languageLinks}</div>}
      <Suspense fallback={null}>
        <PublishedSectionHome section="BLOG" locale={locale} tenantSlug={tenantSlug}
          fallback={archive} unavailable={archive}
          blogEditorial={({ slots, latestLimit, latestList, latestCategoryId, rootCategoriesOnly, categoryLimit, publishedCategoriesOnly, featuredPinnedOnly, featuredWide, featuredSlug, storyBylines, hiddenExcerpts, tagLimit, searchCategoryId, archiveLabel, latestTag }) => {
            const showFeatured = slots.includes("featured-v1");
            const showCategories = slots.includes("categories-v1");
            const showLatest = slots.includes("latest-v1");
            const showSearch = slots.includes("search-v1");
            const showArchive = slots.includes("archive-v1");
            const bylineProps = (slot: "featured-v1" | "latest-v1") => {
              const mode = storyBylines[slot] ?? "both";
              return {
                showAuthor: mode === "both" || mode === "author",
                showPublicationDate: mode === "both" || mode === "date",
              };
            };
            // Keep the embedded search on existing pages unless a dedicated slot was placed.
            const shared = {
              tenantSlug, locale, indexHref, latestLimit, rootCategoriesOnly, featuredPinnedOnly, featuredSlug,
              showFeatured, showLatest, latestCategoryId, latestTag, hideUnfilteredArchive: showArchive,
              publishedCategoriesOnly: publishedCategoriesOnly === true,
            };
            return {
              ...(showFeatured && { "featured-v1": <BlogEditorialSlotData {...shared}
                section="featured" featuredWide={featuredWide}
                showExcerpt={!hiddenExcerpts?.includes("featured-v1")} {...bylineProps("featured-v1")} showEmbeddedSearch={!showSearch && !showLatest && !showCategories} /> }),
              ...(showCategories && { "categories-v1": <BlogEditorialSlotData {...shared}
                section="categories" categoryLimit={categoryLimit} showEmbeddedSearch={!showSearch && !showLatest} /> }),
              ...(showLatest && { "latest-v1": <BlogEditorialSlotData {...shared}
                section="latest" latestList={latestList}
                showExcerpt={!hiddenExcerpts?.includes("latest-v1")} {...bylineProps("latest-v1")} showEmbeddedSearch={!showSearch} /> }),
              ...(showSearch && { "search-v1": <BlogEditorialSearch indexHref={indexHref} locale={locale} searchCategoryId={searchCategoryId} hideUnfilteredArchive={showArchive} /> }),
              ...(showArchive && { "archive-v1": <BlogEditorialArchive locale={locale} indexHref={indexHref} label={archiveLabel} /> }),
              ...(slots.includes("rss-v1") && { "rss-v1": <BlogEditorialRss locale={locale} /> }),
              ...(slots.includes("tags-v1") && {
                "tags-v1": <BlogEditorialTagData tenantSlug={tenantSlug} locale={locale} indexHref={indexHref} limit={tagLimit ?? 12} />,
              }),
            };
          }}
        />
      </Suspense>
    </>
  );
}
