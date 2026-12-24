'use client';

import React from 'react';
import Link from '@/shared/locale/shopper-navigation';
import {
  Pin,
  Lock,
  Plus,
  Search,
  X,
  CheckCircle2,
  Flame,
  Sparkles,
  MessageSquare,
} from 'lucide-react';
import type { ForumTopicListItem } from '../api/forum';
import { AuthorBadge } from './member-card';
import { useComposer } from '../context/composer-context';
import { TopicStatusLabel } from './topic-status-label';
import { useTranslations } from '@rustok/next-fluent';

import { hasTopicFeedNarrowing, type TopicFilterTab } from './topic-feed-selection';
import { forumFeedHref, forumReplyHref, forumTopicFeedHref, forumTopicHref } from './category-route';
import { isForumReplyId } from './reply-anchor';
import { THREAD_REPLIES } from './thread-outline';

interface TopicFeedProps {
  /** The first page is still in flight; the empty state must not claim there is nothing. */
  isLoading?: boolean;
  /** A failed owner read must not masquerade as an empty or all-read forum. */
  hasError?: boolean;
  topics: ForumTopicListItem[];
  /** Count of loaded, audience-visible items, not a global category aggregate. */
  total: number;
  activeTab: TopicFilterTab;
  searchQuery: string;
  searchHref?: string;
  feedHref: string;
  clearSearchHref?: string;
  clearTagHref?: string;
  resetFiltersHref?: string;
  tagId?: string;
  onSearchChange: (query: string) => void;
  onTabChange: (tab: TopicFilterTab) => void;
  isAuthenticated: boolean;
  hideNewTopic?: boolean;
  hideFilters?: boolean;
  hasMore: boolean;
  onLoadMore: () => void;
  selectedTopicId: string | null;
  onSelectTopic?: (topicId: string) => void;
  selectedCategoryId: string | null;
  locale?: string;
}

type TopicFeedControlsProps = Pick<TopicFeedProps,
  'activeTab' | 'searchQuery' | 'total' | 'searchHref' | 'clearSearchHref' |
  'resetFiltersHref' | 'onSearchChange' | 'onTabChange'>;

/** One route-owned selection can render its controls inside the feed or in an authored block. */
export function TopicFeedControls({
  activeTab, searchQuery, total, searchHref, clearSearchHref,
  resetFiltersHref, onSearchChange, onTabChange,
}: TopicFeedControlsProps) {
  const forum = useTranslations('Forum');
  const unreadCountTotal = activeTab === 'unread' ? total : 0;
  const solvedCountTotal = activeTab === 'solved' ? total : 0;
  const hasSearch = Boolean(searchQuery.trim());
  const canResetLocalFilters = activeTab !== 'latest' || hasSearch;
  const handleResetFilters = () => {
    onTabChange('latest');
    onSearchChange('');
  };
  const clearSearchClass = "absolute end-2.5 top-1/2 -translate-y-1/2 rounded-full p-0.5 text-muted-foreground transition hover:text-foreground";

  return (
    <>
      {/* Filter Tabs and Search Bar */}
      <div className="grid min-w-0 gap-3">
        {/* Discourse/NodeBB Filter Tabs */}
        <div role="group" aria-label={forum('topicFeed')} className="grid min-w-0 grid-cols-[repeat(auto-fit,minmax(min(100%,7rem),1fr))] gap-1 rounded-2xl border border-border bg-muted/30 p-1">
          <button
            type="button"
            onClick={() => onTabChange('latest')}
            aria-pressed={activeTab === 'latest'}
            className={`flex min-w-0 flex-wrap items-center justify-center gap-1.5 rounded-xl px-2 py-1.5 text-xs font-semibold [overflow-wrap:anywhere] transition ${
              activeTab === 'latest'
                ? 'bg-background text-foreground shadow-xs'
                : 'text-muted-foreground hover:text-foreground'
            }`}
          >
            <Sparkles aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-primary" />
            {forum('latest')}
          </button>

          <button
            type="button"
            onClick={() => onTabChange('top')}
            aria-pressed={activeTab === 'top'}
            className={`flex min-w-0 flex-wrap items-center justify-center gap-1.5 rounded-xl px-2 py-1.5 text-xs font-semibold [overflow-wrap:anywhere] transition ${
              activeTab === 'top'
                ? 'bg-background text-foreground shadow-xs'
                : 'text-muted-foreground hover:text-foreground'
            }`}
          >
            <Flame aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-amber-500" />
            {forum('top')}
          </button>

          <button
            type="button"
            onClick={() => onTabChange('unread')}
            aria-pressed={activeTab === 'unread'}
            className={`flex min-w-0 flex-wrap items-center justify-center gap-1.5 rounded-xl px-2 py-1.5 text-xs font-semibold [overflow-wrap:anywhere] transition ${
              activeTab === 'unread'
                ? 'bg-background text-foreground shadow-xs'
                : 'text-muted-foreground hover:text-foreground'
            }`}
          >
            <MessageSquare aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-blue-500" />
            {forum('unread')}
            {unreadCountTotal > 0 && (
              <span className="ms-0.5 rounded-full bg-blue-500/20 px-1.5 py-0.5 text-[10px] font-bold text-blue-600 dark:text-blue-400">
                {unreadCountTotal}
              </span>
            )}
          </button>

          <button
            type="button"
            onClick={() => onTabChange('solved')}
            aria-pressed={activeTab === 'solved'}
            className={`flex min-w-0 flex-wrap items-center justify-center gap-1.5 rounded-xl px-2 py-1.5 text-xs font-semibold [overflow-wrap:anywhere] transition ${
              activeTab === 'solved'
                ? 'bg-background text-foreground shadow-xs'
                : 'text-muted-foreground hover:text-foreground'
            }`}
          >
            <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-emerald-500" />
            {forum('solved')}
            {solvedCountTotal > 0 && (
              <span className="ms-0.5 rounded-full bg-emerald-500/20 px-1.5 py-0.5 text-[10px] font-bold text-emerald-600 dark:text-emerald-400">
                {solvedCountTotal}
              </span>
            )}
          </button>
        </div>

        {/* Real-time Search Box */}
        <div className="relative min-w-0 w-full">
          <Search className="pointer-events-none absolute start-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
          <input
            type="search"
            value={searchQuery}
            onChange={(e) => onSearchChange(e.target.value)}
            aria-label={forum('searchPlaceholder')}
            placeholder={forum('searchPlaceholder')}
            className="w-full rounded-2xl border border-border bg-background/80 py-1.5 ps-9 pe-8 text-xs text-foreground placeholder:text-muted-foreground focus:border-primary focus:outline-hidden [&::-webkit-search-cancel-button]:hidden"
          />
          {clearSearchHref ? (
            <Link href={clearSearchHref} replace={true} aria-label={forum('clearSearch')} className={clearSearchClass}>
              <X className="h-3 w-3" />
            </Link>
          ) : searchQuery && (
            <button
              type="button"
              aria-label={forum('clearSearch')}
              onClick={() => onSearchChange('')}
              className={clearSearchClass}
            >
              <X className="h-3 w-3" />
            </button>
          )}
        </div>
      </div>

      {(searchHref || canResetLocalFilters) && (
        <div className="flex flex-wrap items-center gap-3 text-xs">
          {searchHref && (
            <Link href={searchHref} prefetch={false} className="inline-flex text-primary underline">
              {forum('searchLink')}
            </Link>
          )}
          {canResetLocalFilters && (resetFiltersHref ? (
            <Link href={resetFiltersHref} replace={true}
              className="rounded-xl border border-border px-3 py-1.5 font-semibold hover:bg-muted">
              {forum('clearFilters')}
            </Link>
          ) : (
            <button type="button" onClick={handleResetFilters}
              className="rounded-xl border border-border px-3 py-1.5 font-semibold hover:bg-muted">
              {forum('clearFilters')}
            </button>
          ))}
        </div>
      )}
    </>
  );
}

export function TopicFeed({
  isLoading = false,
  hasError = false,
  topics,
  total,
  activeTab,
  searchQuery,
  searchHref,
  feedHref,
  clearSearchHref,
  clearTagHref,
  resetFiltersHref,
  tagId,
  onSearchChange,
  onTabChange,
  isAuthenticated,
  hideNewTopic = false,
  hideFilters = false,
  hasMore,
  onLoadMore,
  selectedTopicId,
  onSelectTopic,
  selectedCategoryId,
  locale,
}: TopicFeedProps) {
  const forum = useTranslations('Forum');
  const { openNewTopic } = useComposer();
  // Order, search, solution and unread selection are already resolved by the owner page.

  const hasSearch = Boolean(searchQuery.trim());
  const canResetLocalFilters = activeTab !== 'latest' || hasSearch;
  const hasSpecificMatchFilter = activeTab === 'unread'
    ? Boolean(hasSearch || tagId)
    : hasTopicFeedNarrowing(activeTab, searchQuery, tagId);

  const handleResetFilters = () => {
    onTabChange('latest');
    onSearchChange('');
  };

  const resetClass = "mt-4 inline-flex items-center gap-1.5 rounded-xl border border-border bg-background px-4 py-2 text-xs font-semibold text-foreground shadow-xs transition hover:bg-muted";

  return (
    <section className="min-w-0 space-y-4 rounded-[1.75rem] border border-border bg-card p-4 shadow-sm 2xl:p-6">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <p className="text-xs font-semibold uppercase tracking-[0.22em] text-muted-foreground">
            {forum('topicFeed')}
          </p>
          <h3 className="mt-2 text-2xl font-semibold text-card-foreground">
            {forum('latestDiscussions')}
          </h3>
        </div>

        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="rounded-full border border-border px-3 py-1 text-xs font-medium text-muted-foreground">
            {forum('loadedThreads', { count: total })}
          </span>
          {!hideNewTopic && (
            <button
              type="button"
              onClick={() => openNewTopic({ categoryId: selectedCategoryId })}
              className="inline-flex items-center gap-1.5 rounded-full bg-primary px-3.5 py-1 text-xs font-semibold text-primary-foreground shadow-xs transition hover:bg-primary/90"
            >
              <Plus className="h-3.5 w-3.5" />
              {forum('newTopic')}
            </button>
          )}
        </div>
      </div>

      {!hideFilters && <TopicFeedControls
        activeTab={activeTab} searchQuery={searchQuery} total={topics.length}
        searchHref={searchHref} clearSearchHref={clearSearchHref}
        resetFiltersHref={resetFiltersHref} onSearchChange={onSearchChange} onTabChange={onTabChange}
      />}

      {/* Topic List */}
      {isLoading && topics.length === 0 ? (
        <div className="rounded-[1.5rem] border border-dashed border-border p-8 text-center text-sm text-muted-foreground">
          {forum('loading')}
        </div>
      ) : activeTab === 'unread' && !isAuthenticated ? (
        <div className="rounded-[1.5rem] border border-dashed border-border p-8 text-center text-sm text-muted-foreground">
          {forum('signInForUnread')}
        </div>
      ) : hasError && topics.length === 0 ? (
        <div className="rounded-[1.5rem] border border-dashed border-border p-8 text-center text-sm text-muted-foreground">
          {forum('errorLoad')}
        </div>
      ) : topics.length === 0 && hasSpecificMatchFilter ? (
        <div className="rounded-[1.5rem] border border-dashed border-border p-8 text-center">
          <h4 className="text-base font-semibold text-card-foreground">
            {forum('noMatchingDiscussions')}
          </h4>
          <p className="mt-2 text-sm text-muted-foreground">
            {forum('noMatchingDiscussionsHint')}
          </p>
          <div className="flex flex-wrap justify-center gap-x-3">
            {clearTagHref && <Link href={clearTagHref} className={resetClass}>{forum('clearTag')}</Link>}
            {canResetLocalFilters && (resetFiltersHref ? (
              <Link href={resetFiltersHref} replace={true} className={resetClass}>{forum('clearFilters')}</Link>
            ) : (
              <button type="button" onClick={handleResetFilters} className={resetClass}>
                {forum('clearFilters')}
              </button>
            ))}
          </div>
        </div>
      ) : activeTab === 'unread' && topics.length === 0 ? (
        <div className="rounded-[1.5rem] border border-dashed border-border p-8 text-center">
          <h4 className="text-base font-semibold text-card-foreground">{forum('noUnreadTopics')}</h4>
          <p className="mt-2 text-sm text-muted-foreground">{forum('noUnreadTopicsHint')}</p>
        </div>
      ) : topics.length === 0 ? (
        <div className="rounded-[1.5rem] border border-dashed border-border p-8 text-center">
          <h4 className="text-base font-semibold text-card-foreground">{forum('noTopicsYet')}</h4>
          <p className="mt-2 text-sm text-muted-foreground">
            {forum('noTopicsYetHint')}
          </p>
          {!hideNewTopic && (
            <button
              type="button"
              onClick={() => openNewTopic({ categoryId: selectedCategoryId })}
              className="mt-4 inline-flex items-center gap-1.5 rounded-xl border border-primary/30 bg-primary/5 px-4 py-2 text-sm font-semibold text-primary transition hover:bg-primary/10"
            >
              <Plus className="h-4 w-4" />
              {forum('startDiscussion')}
            </button>
          )}
        </div>
      ) : (
        <div className="space-y-3">
          {topics.map((topic) => {
            const isSelected = selectedTopicId === topic.id;
            const feedContext = {
              category: selectedCategoryId, tag: tagId, search: searchQuery, tab: activeTab,
            };
            // The owner-selected locale and slug identify the canonical public
            // topic. Do not generate the legacy UUID compatibility path from
            // the feed's requested locale (which may differ on fallback).
            const topicRoute = locale ? forumTopicHref(topic) : undefined;
            const topicHref = topicRoute ? forumTopicFeedHref(topicRoute, feedContext) : undefined;
            const solutionRoute = isForumReplyId(topic.solutionReplyId)
              ? forumReplyHref(topic, topic.solutionReplyId)
              : undefined;
            const solutionHref = solutionRoute ? forumTopicFeedHref(solutionRoute, feedContext) : undefined;
            const solvedBadgeClass = "inline-flex items-center gap-1 rounded-full bg-emerald-500/15 px-2.5 py-0.5 text-[11px] font-medium text-emerald-700 dark:text-emerald-300";
            const solvedBadge = <><CheckCircle2 className="h-3 w-3" aria-hidden="true" /> {forum('solved')}</>;
            const replyCount = (
              <>
                <span className="font-semibold text-foreground">{topic.replyCount}</span>
                <span className="text-muted-foreground">{forum('replies')}</span>
              </>
            );
            return (
              <div
                key={topic.id}
                onClick={() => onSelectTopic?.(topic.id)}
                className={`block min-w-0 cursor-pointer rounded-[1.5rem] border p-4 transition ${
                  isSelected
                    ? 'border-primary/50 bg-primary/5 shadow-xs'
                    : 'border-border bg-background/60 hover:border-border/80 hover:bg-muted/30'
                }`}
              >
                <div className="flex flex-wrap items-start justify-between gap-4">
                  <div className="min-w-0 grow basis-48 space-y-3 [overflow-wrap:anywhere]">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="rounded-full bg-muted px-2.5 py-0.5 text-[11px] font-medium text-muted-foreground">
                        <TopicStatusLabel status={topic.status} />
                      </span>
                      <span
                        dir="ltr"
                        className="rounded-full border border-border px-2.5 py-0.5 text-[11px] font-medium text-muted-foreground"
                      >
                        {topic.effectiveLocale}
                      </span>

                      {/* Solved Badge */}
                      {solutionHref ? (
                        <Link href={solutionHref} aria-label={forum('jumpToSolution')} title={forum('jumpToSolution')}
                          onClick={event => event.stopPropagation()}
                          className={`${solvedBadgeClass} hover:underline focus-visible:outline-2 focus-visible:outline-primary`}>
                          {solvedBadge}
                        </Link>
                      ) : topic.solutionReplyId ? <span className={solvedBadgeClass}>{solvedBadge}</span> : null}

                      {/* Unread Badge */}
                      {topic.isUnread && (
                        <span className="inline-flex items-center gap-1.5 rounded-full bg-sky-500/15 px-2.5 py-0.5 text-[11px] font-medium text-sky-700 dark:text-sky-300">
                          <span aria-hidden="true" className="h-1.5 w-1.5 shrink-0 rounded-full bg-current" />
                          {topic.unreadCount ? `${topic.unreadCount} ${forum('unread')}` : forum('fresh')}
                        </span>
                      )}

                      {/* Pinned Badge */}
                      {topic.isPinned && (
                        <span className="inline-flex items-center gap-1 rounded-full bg-amber-500/15 px-2.5 py-0.5 text-[11px] font-medium text-amber-700 dark:text-amber-300">
                          <Pin className="h-3 w-3 shrink-0" aria-hidden="true" /> {forum('pinned')}
                        </span>
                      )}

                      {/* Locked Badge */}
                      {topic.isLocked && (
                        <span className="inline-flex items-center gap-1 rounded-full bg-destructive/10 px-2.5 py-0.5 text-[11px] font-medium text-destructive">
                          <Lock className="h-3 w-3 shrink-0" aria-hidden="true" /> {forum('locked')}
                        </span>
                      )}

                      {/* Vote Score Badge */}
                      {topic.voteScore !== undefined && topic.voteScore > 0 && (
                        <span className="inline-flex items-center gap-1 rounded-full border border-border px-2 py-0.5 text-[11px] font-medium text-muted-foreground">
                          ▲ {topic.voteScore}
                        </span>
                      )}
                    </div>

                    <div>
                      <h4 className="text-lg font-semibold text-foreground">
                        {topicHref ? (
                          <Link
                            href={topicHref}
                            onClick={event => event.stopPropagation()}
                            className="hover:underline"
                          ><bdi lang={topic.effectiveLocale} dir="auto">{topic.title}</bdi></Link>
                        ) : <bdi lang={topic.effectiveLocale} dir="auto">{topic.title}</bdi>}
                      </h4>
                      {onSelectTopic && (
                        <button
                          type="button"
                          aria-pressed={isSelected}
                          onClick={event => {
                            event.stopPropagation();
                            onSelectTopic(topic.id);
                          }}
                          className="mt-1 text-xs text-muted-foreground hover:text-foreground hover:underline"
                        >{forum('previewTopic')}</button>
                      )}
                    </div>

                    {topic.tagTerms.length > 0 && (
                      <ul lang={locale} className="flex flex-wrap gap-1.5">
                        {topic.tagTerms.map(({ id, name }) => (
                          <li key={id} className="min-w-0">
                            <Link
                              href={forumFeedHref(feedHref, id, searchQuery, activeTab)}
                              aria-current={id === tagId ? 'true' : undefined}
                              onClick={event => event.stopPropagation()}
                              dir="auto"
                              title={name}
                              className="block max-w-40 truncate rounded-full border border-border px-2.5 py-0.5 text-xs text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:outline-2 focus-visible:outline-primary aria-[current=true]:border-primary aria-[current=true]:text-primary"
                            >#{name}</Link>
                          </li>
                        ))}
                      </ul>
                    )}
                  </div>
                  {topic.coverUrl && <TopicCoverThumbnail key={topic.coverUrl} url={topic.coverUrl} />}
                </div>
                <div className="mt-3 flex min-w-0 flex-wrap items-center justify-between gap-2 border-t border-border/50 pt-3">
                  <AuthorBadge authorId={topic.authorId} compact />
                  <div className="ms-auto min-w-0">
                    {topicHref && topic.replyCount > 0 ? (
                      <a
                        href={`${topicHref}#${THREAD_REPLIES}`}
                        onClick={event => event.stopPropagation()}
                        className="inline-flex max-w-full flex-wrap items-center gap-1.5 rounded-full border border-border px-2.5 py-1 text-xs hover:underline focus-visible:outline-2 focus-visible:outline-primary"
                      >{replyCount}</a>
                    ) : <span className="inline-flex max-w-full flex-wrap items-center gap-1.5 rounded-full border border-border px-2.5 py-1 text-xs">{replyCount}</span>}
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      )}
      {hasMore && (
        <button
          type="button"
          onClick={onLoadMore}
          disabled={isLoading}
          className="w-full rounded-xl border border-border bg-background px-4 py-2 text-sm font-medium text-foreground transition hover:bg-muted disabled:opacity-50"
        >
          {isLoading ? forum('loading') : forum('loadMoreTopics')}
        </button>
      )}
    </section>
  );
}

function TopicCoverThumbnail({ url }: { url: string }) {
  const [failed, setFailed] = React.useState(false);
  return failed ? null : (
    <div className="ms-auto flex max-w-full shrink-0 flex-wrap items-start justify-end">
      <img src={url} alt="" loading="lazy" decoding="async"
        className="h-14 w-20 shrink-0 rounded-lg object-cover 2xl:h-16 2xl:w-24" onError={() => setFailed(true)} />
    </div>
  );
}
