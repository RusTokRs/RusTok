/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { getSectionIndexHref } from "@/features/section-home/routes";
import type { Metadata } from "next";
import { notFound, permanentRedirect } from "next/navigation";
import { storefrontGraphql } from "@/shared/lib/graphql.server";
import {
  getStorefrontTenantId,
  getStorefrontTenantSlug,
} from "@/shared/api/modules";
import { buildRequestSeoMetadata } from "@/shared/seo/request-site.server";
import { getRequestSiteUrl } from "@/shared/seo/request-site.server";
import { resolveSeoPageContextForRoute } from "@/shared/seo/runtime";
import { getRequestCspNonce } from "@/shared/security/nonce";
import {
  fetchPublishedPost,
  fetchPublishedPosts,
  BlogPostDetailView,
  type BlogPostSummary,
  parseCommentsPage,
  parseBlogArticleLayout,
  blogLayoutHref,
} from "@rustok/blog-frontend";

interface BlogPostPageProps {
  params: Promise<{ locale: string; slug: string }>;
  searchParams?: Promise<Record<string, string | string[] | undefined>>;
}

export async function generateMetadata({
  params,
}: BlogPostPageProps): Promise<Metadata> {
  const { locale, slug } = await params;
  const tenantSlug = getStorefrontTenantSlug();
  const tenantId = getStorefrontTenantId();

  // Metadata must not mistake a failed owner read for a missing article.
  // A retired slug resolves to the live post, whose current slug owns the
  // canonical metadata route just as it does the permanent page redirect.
  const post = tenantId
    ? await fetchPublishedPost(
        storefrontGraphql,
        tenantId,
        tenantSlug,
        slug,
        locale
      )
    : null;

  const path = `/blog/${encodeURIComponent(post?.slug ?? slug)}`;
  const seoResolution = await resolveSeoPageContextForRoute({
    locale,
    route: path,
  });

  // Explicit SEO fields win; otherwise use the localized post content.
  // The default description is localized, never a hard-coded English string
  // for non-English pages.
  const title = post?.seoTitle || post?.title || slug;
  const defaultDescription =
    locale === "ru"
      ? "Читайте эту статью в блоге RusToK."
      : "Read this article on RusToK Blog.";
  const description = post?.seoDescription || post?.excerpt || defaultDescription;

  return buildRequestSeoMetadata({
    locale,
    title: `${title} | RusToK Blog`,
    description,
    path,
    context: seoResolution.context,
  });
}

export default async function BlogPostPage({
  params,
  searchParams,
}: BlogPostPageProps) {
  const { locale, slug } = await params;
  const query = (await searchParams) ?? {};
  const tenantSlug = getStorefrontTenantSlug();
  const tenantId = getStorefrontTenantId();

  if (!tenantId) {
    notFound();
  }

  const commentsPage = parseCommentsPage(query.commentsPage);
  const layout = parseBlogArticleLayout(query.layout);

  // A failed GraphQL request is not a missing article. Let the route error
  // boundary report backend failure; only an actual null post is a 404.
  const post = await fetchPublishedPost(
    storefrontGraphql,
    tenantId,
    tenantSlug,
    slug,
    locale,
    commentsPage,
    20
  );

  if (!post) {
    notFound();
  }

  // The post was resolved through a retired slug (or the slug was otherwise
  // non-canonical): redirect permanently to the current canonical slug.
  if (post.slug && post.slug !== slug) {
    permanentRedirect(blogLayoutHref(`/${locale}/blog/${encodeURIComponent(post.slug)}`, {
      layout: layout === "sidebar" ? undefined : layout,
      commentsPage: commentsPage > 1 ? commentsPage : undefined,
    }));
  }

  // Related articles: same category first (when the post has one), then the
  // most recent posts to fill up to three. Both reads use the requested locale.
  let unfilteredRead: Promise<BlogPostSummary[] | null> | undefined;
  const readUnfiltered = () => unfilteredRead ??= fetchPublishedPosts(
    storefrontGraphql, tenantId, tenantSlug, null, 5, undefined, undefined, locale,
  ).then(({ items }) => items, () => null);
  const sidebarRead = layout === "sidebar" ? readUnfiltered() : null;
  const categoryItems = post.categoryId
    ? await fetchPublishedPosts(
        storefrontGraphql, tenantId, tenantSlug, null, 4, undefined, post.categoryId, locale,
      ).then(({ items }) => items, () => [])
    : [];
  const seen = new Set([post.id]);
  const relatedPosts: BlogPostSummary[] = [];
  const addRelated = (items: BlogPostSummary[]) => {
    for (const item of items) {
      if (relatedPosts.length === 3) break;
      if (!item.slug || item.slug === post.slug || seen.has(item.id)) continue;
      seen.add(item.id);
      relatedPosts.push(item);
    }
  };
  addRelated(categoryItems);
  if (relatedPosts.length < 3) addRelated((await readUnfiltered()) ?? []);
  const sidebarPosts = await sidebarRead;
  const recentPosts = sidebarPosts?.filter((item) => item.id !== post.id).slice(0, 4) ?? null;

  return (
    <BlogPostDetailView
      post={post}
      locale={locale}
      indexHref={await getSectionIndexHref("blog", locale)}
      slug={slug}
      tenantSlug={tenantSlug}
      tenantId={tenantId}
      commentsPage={commentsPage}
      layout={layout}
      relatedPosts={relatedPosts}
      recentPosts={recentPosts}
      siteUrl={await getRequestSiteUrl()}
      nonce={await getRequestCspNonce()}
    />
  );
}
