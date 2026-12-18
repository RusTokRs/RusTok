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
  fetchBlogTags,
  BlogListingView,
  BlogEditorialSection,
  type BlogPostSummary,
  parseSearchPage,
  parseBlogListingLayout,
  blogLayoutHref,
} from "@rustok/blog-frontend";

import { sectionIndexHref, type SectionQuery } from "./routes";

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
        "application/rss+xml": `/${locale}/blog/feed.xml`,
      },
    },
  };
}

const loadEditorialFeed = cache(async (tenantId: string | null, tenantSlug: string | null, locale: string) => {
  if (!tenantId) return null;
  return fetchPublishedPosts(storefrontGraphql, tenantId, tenantSlug, null, 6, undefined, undefined, locale)
    .then(({ items }) => items, () => null);
});

const loadEditorialDirectory = cache(async (tenantSlug: string | null, locale: string, rootOnly: boolean) => {
  if (!tenantSlug) return null;
  return fetchBlogCategoryDirectory(storefrontGraphql, tenantSlug, locale, rootOnly).catch(() => null);
});

async function BlogEditorialSlotData({
  tenantId, tenantSlug, rootCategoriesOnly, ...input
}: Omit<React.ComponentProps<typeof BlogEditorialSection>, "posts" | "directory"> & {
  tenantId: string | null;
  tenantSlug: string | null;
  rootCategoriesOnly: boolean;
}) {
  // A categories-only artifact never reads posts, and the article slots
  // share one request-local feed independently of the directory.
  const posts = input.section === "categories" ? null : await loadEditorialFeed(tenantId, tenantSlug, input.locale);
  const directory = input.section === "categories" ? await loadEditorialDirectory(tenantSlug, input.locale, rootCategoriesOnly) : null;
  return <BlogEditorialSection {...input} posts={posts} directory={directory} />;
}

async function BlogArchive({
  locale, indexHref, query, languageLinks,
}: {
  locale: string;
  indexHref: string;
  query: SectionQuery;
  languageLinks?: React.ReactNode;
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
    return blogLayoutHref(indexHref, {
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
    <BlogListingView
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

export async function renderBlogIndex(locale: string, segment: string, query: SectionQuery, languageLinks?: React.ReactNode) {
  const indexHref = sectionIndexHref(locale, segment);
  const isBaseView = !["q", "search", "tag", "category", "after", "page", "view", "layout"]
    .some((key) => Object.hasOwn(query, key));

  const archive = <BlogArchive locale={locale} indexHref={indexHref} query={query}
    languageLinks={isBaseView ? undefined : languageLinks} />;
  if (!isBaseView) return archive;

  const tenantSlug = getStorefrontTenantSlug();
  const tenantId = getStorefrontTenantId();
  return (
    <>
      {languageLinks && <div className="mx-auto max-w-7xl px-4 pt-4">{languageLinks}</div>}
      <Suspense fallback={null}>
        <PublishedSectionHome section="BLOG" locale={locale} tenantSlug={tenantSlug}
          fallback={archive} unavailable={archive}
          blogEditorial={({ slots, latestLimit, rootCategoriesOnly, featuredPinnedOnly }) => {
            const shared = {
              tenantId, tenantSlug, locale, indexHref, latestLimit, rootCategoriesOnly, featuredPinnedOnly,
              showFeatured: slots.includes("featured-v1"),
              showCategories: slots.includes("categories-v1"),
              showLatest: slots.includes("latest-v1"),
            };
            return {
              ...(shared.showFeatured && { "featured-v1": <BlogEditorialSlotData {...shared} section="featured" /> }),
              ...(shared.showCategories && { "categories-v1": <BlogEditorialSlotData {...shared} section="categories" /> }),
              ...(shared.showLatest && { "latest-v1": <BlogEditorialSlotData {...shared} section="latest" /> }),
            };
          }}
        />
      </Suspense>
    </>
  );
}
