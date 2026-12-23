'use client';

import React, { useEffect, useRef, useState } from 'react';
import { revealScrollportItem } from '@/shared/ui/table-of-contents-scroll';
import Link from '@/shared/locale/shopper-navigation';
import { ForumCategoryImage } from './category-media';
import { forumCategoryLink, forumFeedHref } from './category-route';
import type { TopicFilterTab } from './topic-feed-selection';
import type { ForumCategoryListItem } from '../api/forum';
import { useTranslations } from '@rustok/next-fluent';

interface CategoryRailProps {
  categories: ForumCategoryListItem[];
  total: number;
  selectedCategoryId: string | null;
  onSwitchToOverview?: () => void;
  indexHref: string;
  tagId?: string;
  search?: string;
  tab?: TopicFilterTab;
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

export function CategoryRail({
  categories,
  total,
  selectedCategoryId,
  onSwitchToOverview,
  indexHref,
  tagId,
  search,
  tab,
}: CategoryRailProps) {
  const forum = useTranslations('Forum');
  const [mobileOpen, setMobileOpen] = useState(false);
  const listRef = useRef<HTMLDivElement>(null);
  const selectedCategory = categories.find((category) => category.id === selectedCategoryId);
  const currentLabel = selectedCategoryId
    ? selectedCategory?.name ?? forum('categories')
    : forum('allTopics');

  useEffect(() => {
    const list = listRef.current;
    if (!list) return;
    const revealCurrent = () => revealScrollportItem(list, ':scope > a[aria-current="page"]');
    revealCurrent();
    if (typeof ResizeObserver === 'undefined') return;
    const resize = new ResizeObserver(revealCurrent);
    resize.observe(list);
    return () => resize.disconnect();
  }, [mobileOpen, selectedCategoryId, categories]);

  return (
    <aside className="space-y-4 rounded-[1.75rem] border border-border bg-card p-5 shadow-sm xl:sticky xl:top-6 xl:self-start">
      <div className="flex min-w-0 items-center justify-between gap-2 xl:items-start">
        <button type="button" aria-expanded={mobileOpen}
          onClick={() => setMobileOpen((open) => !open)}
          className="flex min-w-0 flex-1 items-center justify-between gap-2 text-start xl:hidden">
          <span className="min-w-0">
            <span className="block text-xs font-semibold uppercase tracking-wider text-muted-foreground">{forum('categories')}</span>
            <bdi lang={selectedCategory?.effectiveLocale} dir="auto" className="block text-sm font-semibold text-foreground [overflow-wrap:anywhere]">{currentLabel}</bdi>
          </span>
          <span aria-hidden="true" className="shrink-0 text-lg leading-none text-muted-foreground">{mobileOpen ? '−' : '+'}</span>
        </button>
        <div className="hidden min-w-0 xl:block">
          <p className="text-xs font-semibold uppercase tracking-[0.22em] text-muted-foreground">
            {forum('categories')}
          </p>
          <h3 className="mt-2 text-xl font-semibold text-card-foreground">
            {forum('communityMap')}
          </h3>
          <p className="mt-2 text-sm leading-6 text-muted-foreground">
            {forum('categoryTotalCount', { count: total })}
          </p>
          <p className="mt-1 text-xs text-muted-foreground">{forum('categoryTotalsHint')}</p>
        </div>
        {onSwitchToOverview && (
          <button
            type="button"
            onClick={onSwitchToOverview}
            title={forum('openCategoryMatrix')}
            className="shrink-0 rounded-full border border-border bg-background p-2 text-xs font-medium text-muted-foreground transition hover:border-primary hover:text-foreground"
          >
            {forum('grid')} ⊞
          </button>
        )}
      </div>

      <div ref={listRef} className={`max-h-[50vh] space-y-2 overflow-y-auto pe-1 xl:max-h-[65vh] ${mobileOpen ? "" : "hidden xl:block"}`}>
        {/* All Categories Option */}
        <Link
          href={forumFeedHref(indexHref, tagId, search, tab)}
          aria-current={!selectedCategoryId ? 'page' : undefined}
          onClick={() => setMobileOpen(false)}
          className={`relative block w-full text-start overflow-hidden rounded-[1.35rem] border p-4 transition ${
            !selectedCategoryId
              ? 'border-primary/50 bg-primary/5 shadow-xs'
              : 'border-border bg-background/50 hover:border-border/80 hover:bg-muted/50'
          }`}
        >
          <span
            className={`absolute inset-y-0 start-0 w-1.5 ${
              !selectedCategoryId ? 'bg-primary' : 'bg-transparent'
            }`}
          />
          <div className="ps-3">
            <h4 className="text-sm font-semibold text-foreground">{forum('allTopics')}</h4>
            <p className="mt-1 text-xs text-muted-foreground">{forum('allTopicsHint')}</p>
          </div>
        </Link>

        {categories.map((category) => {
          const isSelected = selectedCategoryId === category.id;
          const isSubcategory = Boolean(category.parentId);
          const description = category.description?.trim() ? category.description : undefined;
          const topicCountLabel = forum('categoryTopicCount', { count: category.topicCount });

          return (
            <Link
              key={category.id}
              href={forumCategoryLink(category, indexHref, tagId, search, tab)}
              aria-current={isSelected ? 'page' : undefined}
              onClick={() => setMobileOpen(false)}
              className={`relative block w-full text-start overflow-hidden rounded-[1.35rem] border p-4 transition ${
                isSubcategory ? 'ms-3 w-[calc(100%-0.75rem)] border-dashed' : ''
              } ${
                isSelected
                  ? 'border-primary/50 bg-primary/5 shadow-xs'
                  : 'border-border bg-background/50 hover:border-border/80 hover:bg-muted/50'
              }`}
            >
              <span
                className={`absolute inset-y-0 start-0 w-1.5 ${colorToBgClass(category.color)}`}
              />
              <div className="ps-3">
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <div className="min-w-0 flex-1 basis-24">
                    <h4 className="text-sm font-semibold text-foreground flex items-center gap-1.5">
                      {isSubcategory && <span aria-hidden="true" className="text-xs text-muted-foreground">↳</span>}
                      <ForumCategoryImage url={category.imageUrl} fallback={category.icon || (Array.from(category.name)[0] ?? "?").toUpperCase()} className="h-6 w-6 rounded-md bg-primary/10 text-xs text-primary" />
                      <bdi lang={category.effectiveLocale} dir="auto" className="min-w-0 [overflow-wrap:anywhere]">{category.name}</bdi>
                    </h4>
                    <p className="mt-1 text-xs text-muted-foreground [overflow-wrap:anywhere]" dir="ltr">
                      c/{category.slug}
                    </p>
                  </div>
                  <span className="max-w-full rounded-full border border-border px-2 py-0.5 text-[11px] font-medium text-muted-foreground [overflow-wrap:anywhere]" title={forum('categoryTopicsTotal')}>
                    {topicCountLabel}
                  </span>
                </div>
                <p lang={description ? category.effectiveLocale : undefined} dir={description ? "auto" : undefined}
                  className="mt-2 line-clamp-2 text-xs text-muted-foreground [overflow-wrap:anywhere]">
                  {description ?? forum('noSectionDescription')}
                </p>
              </div>
            </Link>
          );
        })}
      </div>
    </aside>
  );
}
