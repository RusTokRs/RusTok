'use client';

import React, { useState, useMemo } from 'react';
import Link from '@/shared/locale/shopper-navigation';
import { ForumCategoryImage, ForumCategoryCover } from './category-media';
import { forumCategoryLink } from './category-route';
import type { TopicFilterTab } from './topic-feed-selection';
import type { ForumCategoryListItem } from '../api/forum';
import { useTranslations } from '@rustok/next-fluent';
import { buildCategoryOverviewHierarchy, filterCategoryOverviewHierarchy } from './category-overview-hierarchy';

interface CategoryOverviewProps {
  categories: ForumCategoryListItem[];
  total: number;
  indexHref: string;
  tagId?: string;
  search?: string;
  tab?: TopicFilterTab;
  className?: string;
}

function colorToBgClass(color?: string | null): string {
  if (!color) return 'bg-primary';
  const hex = color.trim().toLowerCase();
  switch (hex) {
    case '#3b82f6': return 'bg-blue-500';
    case '#10b981': return 'bg-emerald-500';
    case '#f59e0b': return 'bg-amber-500';
    case '#ef4444': return 'bg-red-500';
    case '#8b5cf6': return 'bg-violet-500';
    case '#ec4899': return 'bg-pink-500';
    case '#06b6d4': return 'bg-cyan-500';
    case '#64748b': return 'bg-slate-500';
    default: return 'bg-primary';
  }
}

function colorToTextClass(color?: string | null): string {
  const bg = colorToBgClass(color);
  return bg.replace(/^bg-/, 'text-');
}

export function CategoryOverview({
  categories,
  total,
  indexHref,
  tagId,
  search,
  tab,
  className = '',
}: CategoryOverviewProps) {
  const forum = useTranslations('Forum');
  const [searchQuery, setSearchQuery] = useState('');

  const hierarchy = useMemo(() => buildCategoryOverviewHierarchy(categories), [categories]);

  const filteredHierarchy = useMemo(
    () => filterCategoryOverviewHierarchy(hierarchy, searchQuery),
    [hierarchy, searchQuery]
  );

  // Aggregate metrics
  const totalSubcategories = useMemo(
    () => hierarchy.reduce((acc, item) => acc + item.subcategories.length, 0),
    [hierarchy]
  );
  const aggregateTopics = useMemo(
    () => hierarchy.reduce((acc, item) => acc + item.totalTopicCount, 0),
    [hierarchy]
  );

  return (
    <div className={`space-y-6 ${className}`}>
      {/* Top Controls & Search Bar */}
      <div className="flex flex-col gap-4 sm:flex-row sm:flex-wrap sm:items-center sm:justify-between rounded-2xl border border-border bg-card p-4 shadow-sm">
        <div className="flex flex-wrap items-center gap-3 text-xs font-medium text-muted-foreground">
          <span className="inline-flex items-center gap-1.5 rounded-full bg-primary/10 px-3 py-1 font-semibold text-primary">
            <span className="h-2 w-2 rounded-full bg-primary" />
            {forum('categoryRootCount', { count: hierarchy.length })}
          </span>
          <span className="inline-flex items-center gap-1.5 rounded-full bg-muted px-3 py-1 text-muted-foreground">
            {forum('categoryTotalCount', { count: total })}
          </span>
          {totalSubcategories > 0 && (
            <span className="inline-flex items-center gap-1.5 rounded-full bg-muted px-3 py-1 text-muted-foreground">
              {forum('categorySubcategoryCount', { count: totalSubcategories })}
            </span>
          )}
          <span className="inline-flex items-center gap-1.5 rounded-full bg-muted px-3 py-1 text-muted-foreground" title={forum('categoryTotalsHint')}>
            {forum('categoryTopicCount', { count: aggregateTopics })}
          </span>
          <span className="text-xs text-muted-foreground">{forum('categoryTotalsHint')}</span>
        </div>

        {/* Realtime Search Input */}
        <div className="relative w-full min-w-0 max-w-sm sm:flex-1 sm:basis-48 flex items-center gap-2">
          <input
            type="search"
            placeholder={forum('filterPlaceholder')}
            aria-label={forum('filterPlaceholder')}
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            className="min-w-0 flex-1 rounded-xl border border-border bg-background px-3.5 py-2 text-sm outline-none transition placeholder:text-muted-foreground focus:border-primary focus:ring-1 focus:ring-primary"
          />
          {searchQuery && (
            <button
              type="button"
              onClick={() => setSearchQuery('')}
              className="shrink-0 text-xs text-muted-foreground hover:text-foreground"
            >
              {forum('clear')}
            </button>
          )}
        </div>
      </div>

      {/* Categories Grid */}
      {filteredHierarchy.length === 0 ? (
        <div className="rounded-[1.75rem] border border-dashed border-border p-12 text-center">
          <div className="mx-auto flex h-12 w-12 items-center justify-center rounded-2xl bg-muted text-muted-foreground">
            📁
          </div>
          <h3 className="mt-4 text-base font-semibold text-foreground">
            {forum('noMatchingCategories')}
          </h3>
          <p className="mt-1 text-sm text-muted-foreground">
            {forum('noMatchingCategoriesHint')}
          </p>
        </div>
      ) : (
        <div className="grid gap-6 md:grid-cols-2">
          {filteredHierarchy.map(({ category, subcategories, totalTopicCount, totalReplyCount }) => {
            const accentColor = category.color || '#3b82f6';
            const description = category.description?.trim() ? category.description : undefined;

            return (
              <div
                key={category.id}
                className="group relative flex min-w-0 flex-col justify-between overflow-hidden rounded-[1.75rem] border border-border bg-card p-4 shadow-sm transition hover:border-primary/40 hover:shadow-md sm:p-6"
              >
                {/* Leading Accent Bar */}
                <span
                  className={`absolute inset-y-0 start-0 w-1.5 transition-all group-hover:w-2 ${colorToBgClass(accentColor)}`}
                />

                <div className="ps-3">
                  <ForumCategoryCover url={category.coverUrl} />
                  {/* Category Header */}
                  <div className="flex flex-wrap items-start justify-between gap-3">
                    <div className="flex min-w-0 grow basis-40 items-start gap-3">
                      <ForumCategoryImage url={category.imageUrl}
                        className={`h-11 w-11 rounded-2xl text-lg font-bold shadow-sm ${colorToBgClass(accentColor)}/15 ${colorToTextClass(accentColor)}`}
                        fallback={category.icon || category.name.slice(0, 2).toUpperCase()} />
                      <div className="min-w-0 flex-1">
                        <Link
                          href={forumCategoryLink(category, indexHref, tagId, search, tab)}
                          className="text-start text-lg font-semibold text-card-foreground transition hover:text-primary [overflow-wrap:anywhere]"
                        >
                          <bdi lang={category.effectiveLocale} dir="auto">{category.name}</bdi>
                        </Link>
                        <div className="mt-0.5 flex items-center gap-2">
                          <bdi dir="ltr" className="font-mono text-xs text-muted-foreground [overflow-wrap:anywhere]">
                            /{category.slug}
                          </bdi>
                        </div>
                      </div>
                    </div>

                    {/* Quick Browse Button */}
                    <Link
                      href={forumCategoryLink(category, indexHref, tagId, search, tab)}
                      className="ms-auto max-w-full rounded-full border border-border bg-background px-3 py-1.5 text-xs font-medium text-foreground transition hover:border-primary hover:bg-muted [overflow-wrap:anywhere]"
                    >
                      {forum('browse')} <span aria-hidden="true" className="inline-block rtl:rotate-180">→</span>
                    </Link>
                  </div>

                  {/* Description */}
                  <p lang={description ? category.effectiveLocale : undefined} dir={description ? "auto" : undefined} className="mt-3 text-sm leading-6 text-muted-foreground line-clamp-2 [overflow-wrap:anywhere]">
                    {description ?? forum('noSectionDescription')}
                  </p>

                  {/* Subcategories (Discourse / NodeBB Style Pill Badges) */}
                  {subcategories.length > 0 && (
                    <div className="mt-5 space-y-2 border-t border-border/60 pt-4">
                      <p className="text-[11px] font-semibold uppercase tracking-[0.2em] text-muted-foreground">
                        {forum('subcategories')}
                      </p>
                      <div className="flex flex-wrap gap-2">
                        {subcategories.map((sub) => {
                          const subColor = sub.color || accentColor;
                          return (
                            <Link
                              key={sub.id}
                              href={forumCategoryLink(sub, indexHref, tagId, search, tab)}
                              className="group/sub inline-flex min-w-0 max-w-full items-center gap-1.5 rounded-full border border-border/80 bg-background/80 px-3 py-1 text-xs font-medium text-foreground transition hover:border-primary/50 hover:bg-muted hover:shadow-sm"
                            >
                              <ForumCategoryImage url={sub.imageUrl} fallback={sub.icon || sub.name.slice(0, 1).toUpperCase()}
                                className={`h-5 w-5 rounded-full text-[10px] text-primary-foreground ${colorToBgClass(subColor)}`} />
                              <span className="min-w-0 [overflow-wrap:anywhere]">
                                {sub.displayPath.map((segment, index) => (
                                  <React.Fragment key={index}>
                                    {index > 0 && " / "}
                                    <bdi lang={segment.effectiveLocale} dir="auto">{segment.name}</bdi>
                                  </React.Fragment>
                                ))}
                              </span>
                              <span className="shrink-0 text-[10px] text-muted-foreground" title={forum('categoryTopicsTotal')} aria-label={`${sub.topicCount} ${forum('categoryTopicsTotal')}`}>
                                {sub.topicCount}
                              </span>
                            </Link>
                          );
                        })}
                      </div>
                    </div>
                  )}
                </div>

                {/* Footer Metrics */}
                <div className="mt-6 flex flex-wrap items-center justify-between gap-2 border-t border-border/40 ps-3 pt-4 text-xs font-medium text-muted-foreground">
                  <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
                    <span className="flex items-center gap-1">
                      <span className="font-semibold text-foreground" title={forum('categoryTopicsTotal')}>{forum('categoryTopicCount', { count: totalTopicCount })}</span>
                    </span>
                    <span className="flex items-center gap-1">
                      <span className="font-semibold text-foreground" title={forum('categoryRepliesTotal')}>{forum('categoryReplyCount', { count: totalReplyCount })}</span>
                    </span>
                  </div>
                  <span className="text-[11px] text-muted-foreground">
                    {forum('categoryLanguage')}: <bdi>{category.effectiveLocale}</bdi>
                  </span>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
