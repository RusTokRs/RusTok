/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { getTranslations } from '@rustok/next-fluent/server';
import React from "react";
import Image from "next/image";
import Link from "@/shared/locale/shopper-navigation";
import { ArrowLeft, Calendar, Clock, Tag } from "lucide-react";
import { RichTextHtml } from "@rustok/richtext/view";
import type { BlogPostDetail, BlogPostSummary } from "../api/posts";
import { AuthorBioCard } from "./author-card";
import { AuthorMiniBadge } from "./author-mini-badge";
import { LayoutNavigation } from "./layout-navigation";
import { BLOG_ARTICLE_LAYOUTS, blogArchiveHref, blogCategoryArchiveHref, blogLayoutHref, type BlogArticleLayout } from "../utils/layout";
import { BlogCommentsSection } from "./blog-comments-section";
import { BlogShareButtons } from "./blog-share-buttons";
import { BlogTableOfContents } from "./blog-toc";
import { CommentsPagination } from "./comments-pagination";
import { PostCard } from "./post-card";
import { RecentPosts } from "./recent-posts";
import { ReactionBar } from "./reaction-bar";
import { ReadingProgressBar } from "./reading-progress-bar";
import { calculateReadingTime, formatReadingTime } from "../utils/reading-time";
import { buildArticleJsonLd, serializeJsonLd } from "../utils/seo-json-ld";
import {
  blogCommentsMessageKey,
  canRenderBlogComments,
} from "../utils/comments-availability";

export interface BlogPostDetailViewProps {
  post: BlogPostDetail;
  locale: string;
  indexHref?: string;
  slug: string;
  tenantSlug: string | null;
  tenantId: string | null;
  commentsPage: number;
  layout?: BlogArticleLayout;
  relatedPosts: BlogPostSummary[];
  recentPosts?: BlogPostSummary[] | null;
  siteUrl: string;
  /** Request-local CSP nonce issued by the storefront proxy. */
  nonce?: string;
}

export async function BlogPostDetailView({
  post,
  locale,
  indexHref = `/${locale}/blog`,
  slug,
  tenantSlug,
  tenantId,
  commentsPage,
  layout = "sidebar",
  relatedPosts,
  recentPosts = [],
  siteUrl,
  nonce,
}: BlogPostDetailViewProps) {
  const t = await getTranslations('Blog');
  const publishedDate = post.publishedAt
    ? new Date(post.publishedAt).toLocaleDateString(locale, {
        year: "numeric",
        month: "long",
        day: "numeric",
      })
    : null;

  const readingMinutes = calculateReadingTime(post.contentPlainText);
  const readingTimeLabel = formatReadingTime(readingMinutes, t);

  const articleUrl = `/${locale}/blog/${encodeURIComponent(post.slug ?? slug)}`;
  const jsonLd = buildArticleJsonLd({
    post,
    url: `${siteUrl}${articleUrl}`,
  });

  const hasSidebar = layout === "sidebar";
  const featuredImage = post.featuredImageUrl ? (
    <div className={`relative w-full overflow-hidden rounded-2xl border border-border bg-muted ${layout === "feature" ? "aspect-[21/9]" : "aspect-video"}`}>
      <Image src={post.featuredImageUrl} unoptimized alt={post.title} fill className="object-cover" priority />
    </div>
  ) : null;
  const comments = post.publicComments;
  const degradedMessageKey = blogCommentsMessageKey(comments.availability, comments.cachedSnapshot);
  const degradedCommentsMessage = degradedMessageKey ? t(degradedMessageKey) : null;

  return (
    <main className="min-h-screen bg-background">
      <ReadingProgressBar locale={locale} />

      {/* Schema.org JSON-LD structured data for article */}
      <script
        type="application/ld+json"
        nonce={nonce}
        dangerouslySetInnerHTML={{ __html: serializeJsonLd(jsonLd) }}
      />

      <article className="mx-auto max-w-6xl px-4 sm:px-6 py-10 space-y-8">
        {/* Navigation Breadcrumb */}
        <div>
          <Link
            href={blogArchiveHref(indexHref)}
            className="inline-flex items-center gap-1.5 text-xs font-medium text-muted-foreground hover:text-foreground transition"
          >
            <ArrowLeft className="h-3.5 w-3.5" />
            <span>{t('article.back')}</span>
          </Link>
        </div>

        <LayoutNavigation
          options={BLOG_ARTICLE_LAYOUTS}
          current={layout}
          href={(next) => blogLayoutHref(articleUrl, {
            layout: next === "sidebar" ? undefined : next,
            commentsPage: commentsPage > 1 ? commentsPage : undefined,
          })}
        />

        {/* Article Header */}
        <header className="space-y-4 border-b border-border pb-6">
          <div className="flex flex-wrap items-center gap-4 text-xs text-muted-foreground">
            {post.categoryName && (post.categoryId ? (
              <Link
                href={blogCategoryArchiveHref(indexHref, post.categoryId)}
                className="rounded-full bg-secondary px-2.5 py-0.5 font-medium text-secondary-foreground text-xs hover:bg-secondary/80 transition-colors"
              >
                {post.categoryName}
              </Link>
            ) : (
              <span className="rounded-full bg-secondary px-2.5 py-0.5 font-medium text-secondary-foreground text-xs">
                {post.categoryName}
              </span>
            ))}

            {post.authorProfile && (
              <AuthorMiniBadge author={post.authorProfile} locale={locale} />
            )}

            {publishedDate && (
              <span className="inline-flex items-center gap-1.5">
                <Calendar className="h-3.5 w-3.5" />
                <span>{publishedDate}</span>
              </span>
            )}

            <span className="inline-flex items-center gap-1.5">
              <Clock className="h-3.5 w-3.5" />
              <span>{readingTimeLabel}</span>
            </span>

            {post.tags.length > 0 && (
              <div className="flex flex-wrap items-center gap-1.5">
                <Tag className="h-3 w-3 text-muted-foreground" />
                {post.tags.map((tag) => (
                  <Link
                    key={tag}
                    href={blogArchiveHref(indexHref, { tag })}
                    className="rounded-full bg-primary/10 px-2.5 py-0.5 font-medium text-primary hover:bg-primary/20 transition text-[11px]"
                  >
                    #{tag}
                  </Link>
                ))}
              </div>
            )}
          </div>

          <h1 className="text-3xl font-extrabold tracking-tight text-foreground sm:text-4xl lg:text-5xl leading-tight">
            {post.title}
          </h1>

          {post.excerpt && (
            <p className="text-lg text-muted-foreground leading-relaxed">
              {post.excerpt}
            </p>
          )}
        </header>

        {layout === "feature" && featuredImage}
        <div className={hasSidebar ? "grid items-start gap-8 lg:grid-cols-12" : "mx-auto max-w-3xl"}>
          <div className={`space-y-8 min-w-0 ${hasSidebar ? "lg:col-span-8" : ""}`}>
            {layout !== "feature" && featuredImage}

            {/* Article Body */}
            <div
              id="article-body"
              className="prose prose-neutral dark:prose-invert max-w-none pt-2"
            >
              <RichTextHtml
                view={post.content}
                contentLocale={post.effectiveLocale}
                className="text-base leading-8 text-foreground/90 space-y-4"
              />
            </div>

            {/* Social Share Buttons & Reactions */}
            <div className="flex flex-wrap items-center justify-between gap-4 py-2 border-y border-border/60">
              <ReactionBar
                postId={post.id}
                version={post.version}
                locale={locale}
                tenantSlug={tenantSlug}
              />
              <BlogShareButtons
                title={post.title}
                url={`${siteUrl}${articleUrl}`}
                locale={locale}
              />
            </div>

            {/* Author Bio Card */}
            {post.authorProfile && (
              <div className="pt-2">
                <AuthorBioCard author={post.authorProfile} locale={locale} />
              </div>
            )}

            {/* Related Articles */}
            {relatedPosts.length > 0 && (
              <section className="pt-8 border-t border-border space-y-4">
                <h3 className="text-xl font-bold text-foreground">
                  {t('article.related')}
                </h3>
                <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
                  {relatedPosts.map((related) => (
                    <PostCard
                      key={related.id}
                      post={related}
                      locale={locale}
                      indexHref={indexHref}
                      href={
                        related.slug
                          ? `/${locale}/blog/${encodeURIComponent(related.slug)}`
                          : null
                      }
                    />
                  ))}
                </div>
              </section>
            )}

            {/* Comments Section */}
            {tenantSlug && tenantId && (
              <div className="space-y-4">
                <BlogCommentsSection
                  key={`${post.id}:${post.effectiveLocale}`}
                  tenantId={tenantId}
                  tenantSlug={tenantSlug}
                  postId={post.id}
                  contentLocale={post.effectiveLocale}
                  comments={comments}
                  degradedMessage={degradedCommentsMessage}
                  locale={locale}
                />

                {canRenderBlogComments(comments.availability) && (
                    <CommentsPagination
                      currentPage={commentsPage}
                      totalItems={comments.total}
                      pageSize={20}
                      baseUrl={`/${locale}/blog/${encodeURIComponent(slug)}`}
                      locale={locale}
                      layout={hasSidebar ? undefined : layout}
                    />
                  )}
              </div>
            )}
          </div>

          {hasSidebar && (
            <aside className="min-w-0 space-y-5 lg:col-span-4">
              <form method="GET" action={indexHref}>
                <input type="hidden" name="view" value="archive" />
                <input type="hidden" name="layout" value="sidebar-right" />
                <input type="search" name="q" aria-label={t('listing.search')}
                  placeholder={t('listing.search')} className="w-full rounded-xl border border-border bg-card px-3 py-2 text-sm" />
              </form>
              {post.categoryId && post.categoryName && (
                <Link href={blogArchiveHref(indexHref, { category: post.categoryId, layout: "sidebar-right" })}
                  className="inline-flex rounded-full bg-secondary px-3 py-1 text-xs font-medium text-secondary-foreground">
                  {post.categoryName}
                </Link>
              )}
              <RecentPosts posts={recentPosts} locale={locale} />
              <BlogTableOfContents contentSelector="#article-body" locale={locale} />
            </aside>
          )}
        </div>
      </article>
    </main>
  );
}
