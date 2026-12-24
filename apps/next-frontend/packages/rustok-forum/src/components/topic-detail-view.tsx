'use client';

import { useCallback, useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { ForumBreadcrumbs } from './forum-breadcrumbs';
import { useForumLayoutRevision, useForumLayoutSlots } from '@/shared/ui/forum-layout-slots';
import Link from '@/shared/locale/shopper-navigation';
import { useStorefrontAuth } from '@/shared/lib/auth-session';
import { TopicTags } from './topic-tags';
import { TopicCoverEditor } from './topic-cover-editor';
import { ForumTopicCoverBanner } from './category-media';
import { TopicSolutionLink } from './topic-solution-link';
import { ThreadParentLink } from './thread-parent-link';
import { AcceptedAnswerBadge } from './accepted-answer-badge';
import { TableOfContents } from '@/shared/ui/table-of-contents';
import { forumBreadcrumbTrail, forumDiscussionReturnHref, forumRelatedTopics, forumReplyHref, forumTopicShareHref } from './category-route';
import type { TopicFilterTab } from './topic-feed-selection';
import { forumThreadActiveAnchor, forumThreadOutline, threadReplyAnchor, THREAD_REPLIES, THREAD_START } from './thread-outline';
import {
  ArrowLeft,
  CheckCircle2,
  Lock,
  MessageSquare,
  Pin,
  Reply as ReplyIcon,
  Share2,
} from 'lucide-react';
import { RichTextHtml } from '@rustok/richtext/view';
import { SavedForumQuotes } from './saved-forum-quotes';
import type {
  ForumCategoryListItem,
  ForumMemberCard,
  ForumReplyDetail,
  ForumTopicDetail,
  ForumTopicListItem,
} from '../api/forum';
import {
  changeForumTopicSolution,
  fetchForumMemberCards,
  fetchAllStorefrontCategories,
  fetchStorefrontReplies,
  fetchStorefrontTopic,
  fetchStorefrontTopics,
  markForumTopicRead,
} from '../api/forum';
import { AuthorBadge, MemberCardProvider } from './member-card';
import { ThreadEndContinuation, TimelineScroller } from './timeline-scroller';
import { Composer } from './composer';
import { QuoteTooltip } from './quote-tooltip';
import { ComposerProvider, useComposer } from '../context/composer-context';
import { TopicStatusLabel } from './topic-status-label';
import { canReplyToTopic } from './topic-reply-availability';
import { useForumAuth } from './use-forum-auth';
import {
  focusForumReplyPost,
  isForumReplyId,
} from './reply-anchor';
import { useTranslations } from '@rustok/next-fluent';
import { loadThreadReplyPages, threadJumpResult, threadPostTotal, type ThreadPostTarget } from './thread-navigation';
import { useThreadNavigation } from './use-thread-navigation';

interface TopicDetailViewProps {
  tenantId?: string | null;
  tenantSlug?: string | null;
  locale: string;
  indexHref?: string;
  returnHref?: string;
  feedCategory?: string;
  categoryFilters?: { tag?: string; search?: string; tab?: TopicFilterTab };
  topicId: string;
  initialTopic?: ForumTopicDetail | null;
  initialReplies?: ForumReplyDetail[];
  initialRepliesTotal?: number;
  /** Cursor after `initialReplies`, so a reply deep link continues paging without refetching. */
  initialRepliesCursor?: string | null;
  /** Reply id addressed by `?reply=` on a search-result or notification link. */
  focusReplyId?: string | null;
}

function TopicDetailContent({
  tenantId,
  tenantSlug,
  locale,
  indexHref = `/${locale}/modules/forum`,
  returnHref,
  feedCategory,
  categoryFilters,
  topicId,
  initialTopic,
  initialReplies = [],
  initialRepliesTotal = 0,
  initialRepliesCursor = null,
  focusReplyId = null,
}: TopicDetailViewProps) {
  const forum = useTranslations('Forum');
  const slots = useForumLayoutSlots();
  const layoutRevision = useForumLayoutRevision();
  const layoutKey = JSON.stringify([layoutRevision, Boolean(slots.opening), Boolean(slots.replies), Boolean(slots.outline)]);
  const { openReply } = useComposer();
  const auth = useForumAuth(tenantSlug);
  const hostAuth = useStorefrontAuth();
  const token = auth && (!tenantSlug || auth.tenant === tenantSlug) ? auth.token : '';
  const contentKey = `${tenantId ?? ''}:${tenantSlug ?? ''}:${locale}:${topicId}:${token}`;
  const [coverOverride, setCoverOverride] = useState<{ key: string; url: string | null } | null>(null);
  const onCoverChange = useCallback((url: string | null) => setCoverOverride({ key: contentKey, url }), [contentKey]);
  const categoryKey = `${tenantId ?? ''}:${tenantSlug ?? ''}:${locale}:${token}`;

  const [content, setContent] = useState<{
    key: string; topic: ForumTopicDetail | null; replies: ForumReplyDetail[];
    nextCursor: string | null;
  } | null>(null);
  // Server-provided content is rendered only until the browser auth state is known.
  // It is request-bound and never cached across viewers by the route.
  const solutionRequest = useRef<{ key: string } | null>(null);
  const [solutionChange, setSolutionChange] = useState<{
    key: string; solutionId?: string | null; pending?: boolean; issue?: 'changed' | 'failed';
  } | null>(null);
  const currentSolutionChange = solutionChange?.key === contentKey ? solutionChange : null;
  const topic = content?.key === contentKey ? content.topic : auth === null ? initialTopic ?? null : null;
  const replies = content?.key === contentKey ? content.replies : auth === null ? initialReplies : [];
  const repliesCursor = content?.key === contentKey ? content.nextCursor : auth === null ? initialRepliesCursor : null;
  const repliesTotal = topic?.replyCount ?? initialRepliesTotal;
  const [categoryPage, setCategoryPage] = useState<{
    key: string; items: ForumCategoryListItem[];
  } | null>(null);
  // A previous viewer's private category names must disappear in the same
  // render as an account/tenant change, not after the next request resolves.
  const categories = categoryPage?.key === categoryKey ? categoryPage.items : [];
  const categoryKeyRef = useRef(categoryKey);
  categoryKeyRef.current = categoryKey;
  const [cards, setCards] = useState<{ key: string; items: ForumMemberCard[] } | null>(null);
  const memberCards = cards?.key === contentKey ? cards.items : [];
  const [copiedLink, setCopiedLink] = useState(false);
  const [loading, setLoading] = useState(true);
  const [loadingReplies, setLoadingReplies] = useState(false);
  const [contentError, setContentError] = useState<string | null>(null);
  const [categoriesError, setCategoriesError] = useState<string | null>(null);
  const [cardsError, setCardsError] = useState<string | null>(null);
  const [readError, setReadError] = useState<string | null>(null);
  const loadError = contentError ?? categoriesError ?? cardsError ?? readError;
  const anchorId = isForumReplyId(focusReplyId) ? focusReplyId.toLowerCase() : undefined;
  const anchorMissing = Boolean(anchorId && content?.key === contentKey &&
    !replies.some((reply) => reply.id === anchorId));
  const anchorAppliedRef = useRef<string | null>(null);
  const readAttemptRef = useRef<{ key: string; status: 'pending' | 'succeeded' | 'failed' } | null>(null);
  const categoryRequest = useRef(0);
  const contentRequest = useRef(0);
  const replyRequest = useRef(0);
  const repliesPendingRef = useRef(false);
  // Do not keep walking reply pages after this surface is unmounted.
  useEffect(() => () => {
    ++replyRequest.current;
    repliesPendingRef.current = false;
  }, []);
  const contentKeyRef = useRef(contentKey);
  contentKeyRef.current = contentKey;

  // Optional suggestions are scoped to the actual admitted topic and viewer.
  // Loading or a failed category feed must not hide the otherwise readable thread.
  const confirmedTopic = content?.key === contentKey ? content.topic : null;
  const relatedKey = auth && confirmedTopic ? JSON.stringify([contentKey, confirmedTopic.categoryId]) : null;
  const relatedKeyRef = useRef(relatedKey);
  relatedKeyRef.current = relatedKey;
  const [relatedPage, setRelatedPage] = useState<{ key: string; items: ForumTopicListItem[] } | null>(null);
  useEffect(() => {
    if (!relatedKey || !confirmedTopic) return;
    let cancelled = false;
    setRelatedPage(null);
    void fetchStorefrontTopics({
      tenantId: tenantId ?? undefined, tenantSlug: tenantSlug ?? undefined,
      token: token || undefined, locale, categoryId: confirmedTopic.categoryId,
    }).then(({ items }) => {
      if (!cancelled && relatedKeyRef.current === relatedKey) setRelatedPage({ key: relatedKey, items });
    }).catch(() => {
      // This optional read must never turn into a thread error or expose an old page.
    });
    return () => { cancelled = true; };
  }, [confirmedTopic, relatedKey, tenantId, tenantSlug, token, locale]);

  async function changeSolution(replyId: string, clear: boolean) {
    if (!token || !topic?.canManageSolution || !hostAuth.isCurrent() ||
        solutionRequest.current?.key === contentKey) return;
    const topicId = topic.id;
    const attempt = { key: contentKey };
    solutionRequest.current = attempt;
    const isCurrent = () => contentKeyRef.current === contentKey &&
      solutionRequest.current === attempt && hostAuth.isCurrent();
    setSolutionChange((previous) => ({
      key: contentKey, pending: true,
      solutionId: previous?.key === contentKey ? previous.solutionId : undefined,
    }));
    try {
      const applied = await changeForumTopicSolution({
        tenantId: tenantId ?? undefined, tenantSlug: tenantSlug ?? undefined,
        token, topicId, replyId, clear,
      });
      if (!isCurrent()) return;
      if (applied) {
        setSolutionChange({ key: contentKey, solutionId: clear ? null : replyId });
      } else {
        // Do not suggest another action against the stale snapshot.
        setSolutionChange({ key: contentKey, issue: 'changed' });
      }
    } catch {
      if (isCurrent()) {
        setSolutionChange((previous) => ({
          ...previous, key: contentKey, pending: false, issue: 'failed',
        }));
      }
    } finally {
      if (solutionRequest.current === attempt) solutionRequest.current = null;
    }
  }

  const loadData = useCallback(async () => {
    if (!auth) return;
    const request = ++contentRequest.current;
    // The first page of a new snapshot supersedes any in-flight older page.
    ++replyRequest.current;
    repliesPendingRef.current = false;
    setLoadingReplies(false);
    setLoading(true);
    setContentError(null);
    try {
      const options = {
        tenantId: tenantId ?? undefined,
        tenantSlug: tenantSlug ?? undefined,
        token: token || undefined,
        topicId,
        locale,
      };
      const topicData = await fetchStorefrontTopic(options);
      if (request !== contentRequest.current || contentKeyRef.current !== contentKey) return;
      if (!topicData) {
        setContent({ key: contentKey, topic: null, replies: [], nextCursor: null });
        return;
      }
      const first = await fetchStorefrontReplies(options);
      if (request !== contentRequest.current || contentKeyRef.current !== contentKey) return;
      const isCurrent = () => request === contentRequest.current && contentKeyRef.current === contentKey;
      const page = anchorId ? await loadThreadReplyPages({
        ...first, replyId: anchorId, isCurrent,
        loadPage: (after) => fetchStorefrontReplies({ ...options, after }),
        onError: () => setContentError(forum('errorLoad')),
      }) : first;
      if (!page || !isCurrent()) return;
      const { items, nextCursor } = page;
      setContent({ key: contentKey, topic: topicData, replies: items, nextCursor });
      const userIds = Array.from(new Set(
        [topicData.authorId, ...items.map((reply) => reply.authorId)].filter(
          (id): id is string => Boolean(id)
        )
      ));
      // Member cards are private supplementary data; a card error must not
      // discard an otherwise successfully loaded topic and its replies.
      if (token && userIds.length) {
        // Do not delay the thread (or its one-shot read receipt) for profiles.
        void fetchForumMemberCards({
          userIds, token, locale, tenantSlug: tenantSlug ?? undefined,
        }).then((loaded) => {
          if (request === contentRequest.current && contentKeyRef.current === contentKey) {
            setCards((previous) => {
              const prior = previous?.key === contentKey ? previous.items : [];
              const merged = new Map([...prior, ...loaded].map((card) => [card.userId, card]));
              return { key: contentKey, items: Array.from(merged.values()) };
            });
            setCardsError(null);
          }
        }).catch(() => {
          if (request === contentRequest.current && contentKeyRef.current === contentKey) {
            setCardsError(forum('errorMemberCards'));
          }
        });
      }
    } catch {
      if (request === contentRequest.current && contentKeyRef.current === contentKey) setContentError(forum('errorLoad'));
    } finally {
      if (request === contentRequest.current && contentKeyRef.current === contentKey) setLoading(false);
    }
  }, [auth, tenantId, tenantSlug, token, topicId, locale, contentKey, anchorId, forum]);

  const loadCategories = useCallback(async () => {
    if (!auth) return;
    const request = ++categoryRequest.current;
    try {
      const page = await fetchAllStorefrontCategories({
        tenantId: tenantId ?? undefined, tenantSlug: tenantSlug ?? undefined,
        token: token || undefined, locale,
      });
      if (request !== categoryRequest.current || categoryKeyRef.current !== categoryKey) return;
      setCategoryPage({ key: categoryKey, items: page.items });
      setCategoriesError(null);
    } catch {
      if (request === categoryRequest.current && categoryKeyRef.current === categoryKey) {
        setCategoriesError(forum('errorLoad'));
      }
    }
  }, [auth, tenantId, tenantSlug, token, locale, categoryKey, forum]);

  useEffect(() => {
    void loadCategories();
    return () => { ++categoryRequest.current; };
  }, [loadCategories]);

  const loadMoreReplies = useCallback(async (target?: ThreadPostTarget, replyId?: string) => {
    if (!auth || !repliesCursor || repliesPendingRef.current) return null;
    const request = ++replyRequest.current;
    const isCurrent = () => request === replyRequest.current && contentKeyRef.current === contentKey;
    repliesPendingRef.current = true;
    setLoadingReplies(true);
    let pageFailed = false;
    try {
      const next = await loadThreadReplyPages({
        items: replies, nextCursor: repliesCursor, target, replyId, isCurrent,
        onError: replyId || target !== undefined ? () => {
          pageFailed = true;
          setContentError(forum('errorLoad'));
        } : undefined,
        loadPage: (after) => fetchStorefrontReplies({
          tenantId: tenantId ?? undefined, tenantSlug: tenantSlug ?? undefined,
          token: token || undefined, topicId, locale, after,
        }),
      });
      if (!next || !isCurrent()) return null;
      if (!pageFailed) setContentError(null);
      setContent((previous) => {
        if (previous?.key !== contentKey) return previous;
        const items = new Map([...previous.replies, ...next.items].map((reply) => [reply.id, reply]));
        return { ...previous, replies: Array.from(items.values()), nextCursor: next.nextCursor };
      });
      if (token) {
        const known = new Set(memberCards.map((card) => card.userId));
        const userIds = Array.from(new Set(next.items.map((reply) => reply.authorId).filter(
          (id): id is string => typeof id === 'string' && !known.has(id)
        )));
        if (userIds.length) {
          void fetchForumMemberCards({
            userIds, token, locale, tenantSlug: tenantSlug ?? undefined,
          }).then((loaded) => {
            if (request !== replyRequest.current || contentKeyRef.current !== contentKey) return;
            setCards((previous) => {
              const prior = previous?.key === contentKey ? previous.items : [];
              const merged = new Map([...prior, ...loaded].map((card) => [card.userId, card]));
              return { key: contentKey, items: Array.from(merged.values()) };
            });
            setCardsError(null);
          }).catch(() => {
            if (request === replyRequest.current && contentKeyRef.current === contentKey) {
              setCardsError(forum('errorMemberCards'));
            }
          });
        }
      }
      return target === undefined ? null : threadJumpResult(next, target, pageFailed);
    } catch {
      if (request === replyRequest.current && contentKeyRef.current === contentKey) setContentError(forum('errorLoad'));
      return null;
    } finally {
      if (isCurrent()) {
        repliesPendingRef.current = false;
        setLoadingReplies(false);
      }
    }
  }, [auth, replies, repliesCursor, tenantId, tenantSlug, token, topicId, locale, contentKey, memberCards, forum]);

  useEffect(() => {
    setCardsError(null);
    setCategoriesError(null);
    setReadError(null);
    setContentError(null);
    setLoadingReplies(false);
  }, [contentKey]);

  useEffect(() => {
    if (auth) void loadData();
    return () => { ++contentRequest.current; };
  }, [auth, loadData]);

  // Automatic opening marks once. Only an explicit retry may repeat a failed
  // receipt; neither rerenders nor concurrent clicks duplicate a pending write.
  const markTopicRead = useCallback(async (retry = false) => {
    if (!token || !topic?.id || (!retry && loading)) return;
    const key = JSON.stringify([token, tenantId, tenantSlug, topic.id]);
    const previous = readAttemptRef.current;
    if (previous?.key === key && (!retry || previous.status !== 'failed')) return;
    const attempt: { key: string; status: 'pending' | 'succeeded' | 'failed' } = { key, status: 'pending' };
    readAttemptRef.current = attempt;
    try {
      await markForumTopicRead({
        tenantId: tenantId ?? undefined,
        tenantSlug: tenantSlug ?? undefined,
        token,
        topicId: topic.id,
        locale,
      });
      attempt.status = 'succeeded';
      if (readAttemptRef.current === attempt && contentKeyRef.current === contentKey) setReadError(null);
    } catch {
      attempt.status = 'failed';
      if (readAttemptRef.current === attempt && contentKeyRef.current === contentKey) setReadError(forum('errorMarkRead'));
    }
  }, [token, topic?.id, loading, tenantId, tenantSlug, locale, contentKey, forum]);

  useEffect(() => { void markTopicRead(); }, [markTopicRead]);

  const retryLoad = useCallback(() => {
    void loadData();
    void loadCategories();
    void markTopicRead(true);
  }, [loadData, loadCategories, markTopicRead]);

  const navigation = useThreadNavigation({
    scopeKey: contentKey, replies, layoutKey,
    hasMore: Boolean(repliesCursor), loadReplies: loadMoreReplies,
  });

  useEffect(() => {
    if (!anchorId || content?.key !== contentKey || !replies.some((reply) => reply.id === anchorId)) return;
    const key = `${contentKey}:${anchorId}:${layoutKey}`;
    if (anchorAppliedRef.current === key) return;
    if (focusForumReplyPost(anchorId, navigation.repliesRef.current ?? navigation.postsRef.current)) anchorAppliedRef.current = key;
  }, [anchorId, content?.key, contentKey, navigation.postsRef, navigation.repliesRef, replies, layoutKey]);

  const getAuthorHandle = (authorId: string | null | undefined): string | undefined => {
    if (!authorId) return undefined;
    const card = memberCards.find((c) => c.userId === authorId);
    return card?.profile.handle;
  };

  const handleShare = async () => {
    try {
      await navigator.clipboard.writeText(forumTopicShareHref(window.location.href));
      setCopiedLink(true);
      setTimeout(() => setCopiedLink(false), 2000);
    } catch {
      // Ignore clipboard error
    }
  };

  const discussionHref = forumDiscussionReturnHref(
    indexHref, categories, { ...categoryFilters, category: feedCategory }, returnHref,
  );

  if (!topic && (auth === null || loading)) {
    return (
      <div className="rounded-[1.75rem] border border-dashed border-border p-12 text-center text-sm text-muted-foreground">
        {forum('loading')}
      </div>
    );
  }

  if (!topic && loadError) {
    return (
      <div className="rounded-[1.75rem] border border-dashed border-destructive/40 p-12 text-center">
        <h3 className="text-xl font-semibold text-card-foreground">{forum('errorLoad')}</h3>
        <p className="mt-2 text-sm text-muted-foreground">{loadError}</p>
        <button
          type="button"
          onClick={retryLoad}
          className="mt-4 inline-flex items-center gap-1.5 rounded-xl border border-border bg-background px-4 py-2 text-xs font-semibold text-foreground shadow-xs transition hover:bg-muted"
        >
          {forum('retry')}
        </button>
      </div>
    );
  }

  if (!topic) {
    return (
      <div className="rounded-[1.75rem] border border-dashed border-border p-12 text-center">
        <h3 className="text-xl font-semibold text-card-foreground">{forum('topicNotFound')}</h3>
        <p className="mt-2 text-sm text-muted-foreground">
          {forum('topicNotFoundHint')}
        </p>
        <Link
          href={discussionHref}
          className="mt-4 inline-flex items-center gap-1.5 rounded-xl border border-border bg-background px-4 py-2 text-xs font-semibold text-foreground shadow-xs transition hover:bg-muted"
        >
          <ArrowLeft className="h-4 w-4" />
          {forum('backToDiscussions')}
        </Link>
      </div>
    );
  }

  const breadcrumbTrail = (
    <ForumBreadcrumbs label={forum('categories')}
      back={{ href: discussionHref, label: forum('backToDiscussions') }}
      items={forumBreadcrumbTrail(indexHref, forum('forumIndex'), categories, topic.categoryId, categoryFilters ?? {}, topic)} />
  );
  const canReply = canReplyToTopic(topic);
  const replyComposer = (
    <Composer
      tenantId={tenantId ?? undefined}
      tenantSlug={tenantSlug ?? undefined}
      locale={locale}
      categories={categories}
      onSubmitted={loadData}
      inlineReplyTopic={slots.composer ? (canReply && token ? { id: topic.id, title: topic.title } : null) : undefined}
    />
  );
  const canManageSolution = Boolean(token && topic.canManageSolution);
  const solutionOverride = currentSolutionChange?.solutionId;
  const solutionReplyId = solutionOverride === undefined ? topic.solutionReplyId : solutionOverride;
  const visibleReplies = solutionOverride === undefined
    ? replies
    : replies.map((reply) => ({ ...reply, isSolution: reply.id === solutionOverride }));
  const { items: outline, postNumbers } = forumThreadOutline(
    visibleReplies, topic.title, forum('replies'), forum('acceptedAnswer'),
  );
  const showTimeline = replies.length > 0 || Boolean(repliesCursor) ||
    navigation.pendingPost !== undefined || navigation.postUnavailable;

  const topicActions = (
    <div className="flex flex-wrap items-center gap-2">
      <button
        type="button"
        onClick={handleShare}
        className="inline-flex items-center gap-1.5 rounded-full border border-border bg-background px-3 py-1 text-xs font-medium text-muted-foreground shadow-xs transition hover:bg-muted hover:text-foreground"
      >
        <Share2 className="h-3.5 w-3.5" />
        <span aria-live="polite">{copiedLink ? forum('copiedLink') : forum('share')}</span>
      </button>
      {canReply && (
        <button
          type="button"
          onClick={() => openReply({ topicId: topic.id, topicTitle: topic.title })}
          className="inline-flex items-center gap-1.5 rounded-full bg-primary px-4 py-1.5 text-xs font-semibold text-primary-foreground shadow-xs transition hover:bg-primary/90"
        >
          <MessageSquare className="h-3.5 w-3.5" />
          {forum('reply')}
        </button>
      )}
    </div>
  );

  const related = forumRelatedTopics(
    relatedPage?.key === relatedKey ? relatedPage.items : [],
    topic, { ...categoryFilters, category: feedCategory },
  );
  const relatedBlock = related.length > 0 ? (
    <section aria-label={forum('relatedTopics')} className="min-w-0 space-y-3 rounded-[1.75rem] border border-border bg-card p-4 sm:p-6">
      <h2 className="text-lg font-semibold text-card-foreground">{forum('relatedTopics')}</h2>
      <ul className="divide-y divide-border">
        {related.map(({ topic: other, href }) => (
          <li key={other.id}>
            <Link href={href} prefetch={false} className="flex min-w-0 flex-wrap items-center justify-between gap-2 py-3 text-sm hover:text-primary">
              <bdi lang={other.effectiveLocale} dir="auto" className="min-w-0 flex-1 font-medium [overflow-wrap:anywhere]">{other.title}</bdi>
              <span className="shrink-0 text-xs text-muted-foreground">{other.replyCount} {forum('replies')}</span>
            </Link>
          </li>
        ))}
      </ul>
    </section>
  ) : null;

  const hasInlinePosts = !slots.opening || !slots.replies;
  const outlineBlock = (
    <div className={slots.outline ? "space-y-3" : "space-y-3 lg:sticky lg:top-20"}>
      <TableOfContents items={outline} activeItemId={forumThreadActiveAnchor(visibleReplies, navigation.currentPost)} sticky={false} collapseOnMobile title={forum('threadContents')} className="[&_ul]:max-h-40 lg:[&_ul]:max-h-[45vh]" />
      <TimelineScroller
        currentPost={navigation.currentPost}
        totalPosts={threadPostTotal(replies.length, repliesTotal, Boolean(repliesCursor))}
        pendingPost={navigation.pendingPost}
        postUnavailable={navigation.postUnavailable}
        onJumpToPost={navigation.jumpToPost}
        isNavigating={navigation.isNavigating || loadingReplies}
        compact
      />
    </div>
  );
  const topicTags = <TopicTags terms={topic.tagTerms} feedHref={discussionHref} locale={topic.effectiveLocale} />;
  const openingBlock = (
    <>
      {/* Topic Title and Status Pillbox */}
      <div id={THREAD_START} data-thread-post-number={1} tabIndex={-1} className="scroll-mt-24 space-y-3">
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
          {topic.isPinned && (
            <span className="inline-flex items-center gap-1 rounded-full bg-amber-500/15 px-2.5 py-0.5 text-[11px] font-medium text-amber-700 dark:text-amber-300">
              <Pin className="h-3 w-3" /> {forum('pinned')}
            </span>
          )}
          {topic.isLocked && (
            <span className="inline-flex items-center gap-1 rounded-full bg-destructive/10 px-2.5 py-0.5 text-[11px] font-medium text-destructive">
              <Lock className="h-3 w-3" /> {forum('locked')}
            </span>
          )}
        </div>

        <h1 data-rustok-forum-live-heading="topic-v1" className="text-3xl font-bold tracking-tight text-foreground sm:text-4xl">
          {topic.title}
        </h1>

        <ForumTopicCoverBanner url={coverOverride?.key === contentKey ? coverOverride.url : topic.coverUrl} />
        {token && topic.canManageCover && <TopicCoverEditor key={contentKey} topicId={topic.id}
          locale={topic.effectiveLocale} tenantSlug={tenantSlug ?? undefined} token={token} onCoverChange={onCoverChange} />}
        {slots.tags ? createPortal(topicTags, slots.tags) : topicTags}
        <TopicSolutionLink topic={{ ...topic, solutionReplyId }} replies={visibleReplies} feedContext={{ ...categoryFilters, category: feedCategory }} />

        <div className="flex flex-wrap items-center justify-between gap-4 pt-2">
          <div className="flex items-center gap-3">
            <AuthorBadge authorId={topic.authorId} />
            <span className="text-xs text-muted-foreground">
              {forum('postedOn', { date: new Date(topic.createdAt).toLocaleDateString() })}
            </span>
          </div>

          <div className="flex items-center gap-3 text-xs text-muted-foreground">
            <span>
              <strong className="text-foreground">{repliesTotal}</strong> {forum('repliesCount')}
            </span>
          </div>
        </div>
      </div>

      {/* Original Post (OP) */}
      <article
        data-forum-post
        data-target-kind="TOPIC"
        data-target-id={topic.id}
        data-content-locale={topic.effectiveLocale}
        data-quote-revision-id={topic.quoteRevisionId ?? undefined}
        data-quote-document={JSON.stringify(topic.body.document)}
        data-quote-title={topic.title}
        data-author-handle={getAuthorHandle(topic.authorId)}
          className="rounded-[1.75rem] border border-border bg-card p-6 shadow-sm"
      >
        <div data-forum-quote-body className="prose prose-sm max-w-none text-foreground dark:prose-invert">
          <RichTextHtml view={topic.body} contentLocale={topic.effectiveLocale} />
        </div>
        <SavedForumQuotes
          key={JSON.stringify([contentKey, topic.quoteRevisionId, topic.effectiveLocale])}
          references={topic.savedQuotes}
          tenantId={tenantId} tenantSlug={tenantSlug} ready={auth !== null} token={token}
        />

        <div className="mt-6 flex items-center justify-between border-t border-border/60 pt-4">
          <div className="flex items-center gap-2">
            <span className="rounded-full bg-muted/60 px-2.5 py-1 text-[11px] font-medium text-muted-foreground">
              #1 OP
            </span>
          </div>
          {canReply && (
            <button
              type="button"
              onClick={() => openReply({ topicId: topic.id, topicTitle: topic.title })}
              className="inline-flex items-center gap-1.5 rounded-xl border border-border bg-background px-3 py-1.5 text-xs font-semibold text-foreground shadow-xs transition hover:bg-muted"
            >
              <ReplyIcon className="h-3.5 w-3.5" />
              {forum('replyToTopic')}
            </button>
          )}
        </div>
      </article>
    </>
  );
  const repliesBlock = (
    <>
      {/* Replies List */}
      <div data-forum-thread-replies="" className="space-y-6">
      {anchorMissing && (repliesCursor ? (
        <button type="button" disabled={loadingReplies}
          onClick={() => void loadMoreReplies(undefined, anchorId)}
          className="rounded-xl border border-border px-4 py-2 text-sm disabled:opacity-60">
          {forum('continueToLinkedPost')}
        </button>
      ) : (
        <p role="status" className="rounded-xl border border-dashed border-border px-4 py-2 text-center text-xs text-muted-foreground">
          {forum('linkedPostUnavailable')}
        </p>
      ))}
      <h2 id={THREAD_REPLIES} tabIndex={-1} className="scroll-mt-24 text-lg font-semibold text-foreground">
        {forum('replies')} ({repliesTotal})
      </h2>
      {currentSolutionChange?.issue && (
        <div className="space-y-1">
          <p role="status" className="text-sm text-destructive">
            {forum(currentSolutionChange.issue === 'changed' ? 'solutionChanged' : 'errorChangeSolution')}
          </p>
          {currentSolutionChange.issue === 'changed' && (
            <button type="button" className="text-xs underline" onClick={() => window.location.reload()}>
              {forum('reloadSolution')}
            </button>
          )}
        </div>
      )}
      {visibleReplies.length > 0 && (
        <div data-forum-reply-list="" className="space-y-4">
          {visibleReplies.map((reply, idx) => {
            const permalink = forumReplyHref(topic, reply.id);
            return (
            <article
              key={reply.id}
              id={threadReplyAnchor(reply.id)}
              tabIndex={-1}
              data-forum-post
              data-thread-post-number={idx + 2}
              data-target-kind="REPLY"
              data-target-id={reply.id}
              data-content-locale={reply.effectiveLocale}
              data-quote-revision-id={reply.quoteRevisionId ?? undefined}
              data-quote-document={JSON.stringify(reply.content.document)}
              data-author-handle={getAuthorHandle(reply.authorId)}
                      className="scroll-mt-24 rounded-[1.75rem] border border-border bg-card p-6 shadow-sm target:ring-2 target:ring-primary/40 data-[focused=true]:border-primary/60 data-[focused=true]:ring-2 data-[focused=true]:ring-primary/40"
            >
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-border/60 pb-3">
                <div className="flex items-center gap-3">
                  <AuthorBadge authorId={reply.authorId} />
                  <span className="text-xs text-muted-foreground">
                    {new Date(reply.createdAt).toLocaleDateString()}
                  </span>
                </div>
                {permalink ? (
                  <a href={permalink} title={forum('replyPermalink')}
                    className="rounded-full bg-muted/60 px-2.5 py-0.5 text-[11px] font-medium text-muted-foreground hover:underline">
                    #{idx + 2}
                  </a>
                ) : <span className="text-xs text-muted-foreground">#{idx + 2}</span>}
              </div>

              <AcceptedAnswerBadge accepted={reply.isSolution} />
              <ThreadParentLink parentId={reply.parentReplyId} postNumbers={postNumbers} />
              <div data-forum-quote-body className="prose prose-sm mt-4 max-w-none text-foreground dark:prose-invert">
                <RichTextHtml view={reply.content} contentLocale={reply.effectiveLocale} />
              </div>
              <SavedForumQuotes
                key={JSON.stringify([contentKey, reply.id, reply.quoteRevisionId, reply.effectiveLocale])}
                references={reply.savedQuotes}
                tenantId={tenantId} tenantSlug={tenantSlug} ready={auth !== null} token={token}
              />

              {(canReply || (canManageSolution && reply.status === 'approved')) && (
                <div className="mt-4 flex flex-wrap items-center justify-end gap-2 border-t border-border/40 pt-3">
                  {canManageSolution && reply.status === 'approved' && (
                    <button
                      type="button"
                      disabled={loading || currentSolutionChange?.pending || currentSolutionChange?.issue === 'changed'}
                      onClick={() => void changeSolution(reply.id, solutionReplyId === reply.id)}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-border px-2.5 py-1 text-xs font-medium hover:bg-muted disabled:opacity-60"
                    >
                      <CheckCircle2 className="h-3 w-3" aria-hidden="true" />
                      {forum(solutionReplyId === reply.id ? 'removeSolution' : 'acceptSolution')}
                    </button>
                  )}
                  {canReply && <button
                    type="button"
                    onClick={() => openReply({
                      topicId: topic.id, topicTitle: topic.title, parentReplyId: reply.id,
                    })}
                    className="inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1 text-xs font-medium text-muted-foreground transition hover:bg-muted hover:text-foreground"
                  >
                    <ReplyIcon className="h-3 w-3" />
                    {forum('reply')}
                  </button>}
                </div>
              )}
            </article>
            );
          })}
        </div>
      )}

      {navigation.navigationIncomplete && (
        <ThreadEndContinuation busy={navigation.isNavigating || loadingReplies}
          onResume={() => void navigation.jumpToPost('last')} />
      )}
      {repliesCursor && (
        <button
          type="button"
          onClick={() => void loadMoreReplies()}
          disabled={loadingReplies}
          className="w-full rounded-xl border border-border bg-background px-4 py-2 text-xs font-semibold text-foreground transition hover:bg-muted disabled:opacity-50"
        >
          {loadingReplies ? forum('loading') : forum('loadMoreReplies')}
        </button>
      )}

      {showTimeline && (
        <div className="flex justify-end lg:hidden">
          <button type="button" onClick={() => navigation.jumpToPost(1)}
            disabled={navigation.isNavigating}
            className="rounded-xl border border-border px-3 py-1.5 text-xs font-medium hover:bg-muted disabled:opacity-50">
            {forum('jumpToBeginning')}
          </button>
        </div>
      )}

      {/* Quick Reply Trigger Bar */}
      {canReply ? (
        <div className="rounded-[1.75rem] border border-dashed border-border bg-muted/20 p-6 text-center">
          <h4 className="text-base font-semibold text-foreground">{forum('joinTheConversation')}</h4>
          <p className="mt-1 text-xs text-muted-foreground">
            {forum('joinTheConversationHint')}
          </p>
          <button
            type="button"
            onClick={() => openReply({ topicId: topic.id, topicTitle: topic.title })}
            className="mt-4 inline-flex items-center gap-2 rounded-full bg-primary px-5 py-2 text-xs font-semibold text-primary-foreground shadow-xs transition hover:bg-primary/90"
          >
            <MessageSquare className="h-4 w-4" />
            {forum('replyToTopic')}
          </button>
        </div>
      ) : (
        <p className="rounded-[1.75rem] border border-dashed border-border p-6 text-center text-sm text-muted-foreground">
          {forum('repliesClosed')}
        </p>
      )}
      </div>
    </>
  );

  return (
    <MemberCardProvider cards={memberCards}>
      <div className="space-y-6">
        {loadError && (
          <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-destructive/30 bg-destructive/10 px-4 py-2 text-xs text-destructive">
            <span>{loadError}</span>
            <button
              type="button"
              onClick={retryLoad}
              className="rounded-xl border border-destructive/30 px-3 py-1 font-semibold transition hover:bg-destructive/15"
            >
              {forum('retry')}
            </button>
          </div>
        )}
        {/* Discourse/NodeBB Breadcrumbs & Header Navigation */}
        <div className="flex flex-wrap items-center justify-between gap-4 border-b border-border/60 pb-4">
          {slots.breadcrumbs ? createPortal(<div lang={locale}>{breadcrumbTrail}</div>, slots.breadcrumbs) : breadcrumbTrail}

          {slots.actions ? createPortal(<div lang={locale}>{topicActions}</div>, slots.actions) : topicActions}
        </div>

        {/* Main Thread Content & Timeline Scroller */}
        <div className={`relative grid gap-6 ${showTimeline && !slots.outline && hasInlinePosts ? "lg:grid-cols-[minmax(0,1fr)_15rem]" : ""}`}>
          {showTimeline && (slots.outline
            ? createPortal(<div lang={locale}>{outlineBlock}</div>, slots.outline)
            : <div className={hasInlinePosts ? "row-start-1 min-w-0 lg:col-start-2" : "min-w-0"}>{outlineBlock}</div>)}
          <div ref={navigation.postsRef} className={hasInlinePosts ? "min-w-0 space-y-6 lg:col-start-1 lg:row-start-1" : "contents"}>
            {slots.opening ? createPortal(<div ref={navigation.openingRef} lang={locale} className="space-y-6">{openingBlock}</div>, slots.opening) : openingBlock}
            {slots.replies ? createPortal(<div ref={navigation.repliesRef} lang={locale}>{repliesBlock}</div>, slots.replies) : repliesBlock}
          </div>
        </div>

        {/* Move the one route-owned composer, not its state or submission path. */}
        {slots.composer ? createPortal(<div lang={locale}>{replyComposer}</div>, slots.composer) : replyComposer}
        {relatedBlock && (slots.relatedTopics ? createPortal(<div lang={locale}>{relatedBlock}</div>, slots.relatedTopics) : relatedBlock)}
        <QuoteTooltip key={JSON.stringify([topic.id, locale])} tenantId={tenantId ?? undefined} tenantSlug={tenantSlug ?? undefined}
          replyTopic={canReply ? { id: topic.id, title: topic.title } : null} />
      </div>
    </MemberCardProvider>
  );
}

export function TopicDetailView(props: TopicDetailViewProps) {
  const auth = useForumAuth(props.tenantSlug);
  return (
    <ComposerProvider tenantId={props.tenantId} tenantSlug={props.tenantSlug}>
      <TopicDetailContent
        {...props}
        // Initial HTML belongs to the server request viewer only. After mount
        // never reuse it when a different browser account reopens this tree.
        initialTopic={auth === null ? props.initialTopic : null}
        initialReplies={auth === null ? props.initialReplies : []}
        initialRepliesCursor={auth === null ? props.initialRepliesCursor : null}
      />
    </ComposerProvider>
  );
}
