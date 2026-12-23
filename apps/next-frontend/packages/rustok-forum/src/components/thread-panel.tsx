'use client';

import React, { useContext, useEffect } from 'react';
import { RichTextHtml } from '@rustok/richtext/view';
import { CheckCheck, MessageSquare, Reply as ReplyIcon, Pin, Lock } from 'lucide-react';
import type { ForumTopicDetail, ForumReplyDetail } from '../api/forum';
import { AuthorBadge, MemberCardContext } from './member-card';
import { ThreadEndContinuation, TimelineScroller } from './timeline-scroller';
import { useComposer } from '../context/composer-context';
import { TopicStatusLabel } from './topic-status-label';
import { canReplyToTopic } from './topic-reply-availability';
import { focusForumReplyPost } from './reply-anchor';
import { forumReplyHref, type ForumFeedContext } from './category-route';
import { TopicTags } from './topic-tags';
import { ForumTopicCoverBanner } from './category-media';
import { TopicSolutionLink } from './topic-solution-link';
import { forumThreadPostNumbers, threadReplyAnchor } from './thread-outline';
import { ThreadParentLink } from './thread-parent-link';
import { AcceptedAnswerBadge } from './accepted-answer-badge';
import { useTranslations } from '@rustok/next-fluent';
import { threadPostTotal, type ThreadJump, type ThreadPostTarget } from './thread-navigation';
import { useThreadNavigation } from './use-thread-navigation';
import { useForumLayoutRevision } from '@/shared/ui/forum-layout-slots';
import { SavedForumQuotes } from './saved-forum-quotes';

interface ThreadPanelProps {
  topic: ForumTopicDetail | null;
  feedHref: string;
  feedContext: ForumFeedContext;
  replies: ForumReplyDetail[];
  repliesTotal: number;
  tenantId?: string | null;
  tenantSlug?: string | null;
  quoteViewerReady?: boolean;
  quoteViewerToken?: string;
  onMarkRead?: (topicId: string) => void;
  isMarkingRead?: boolean;
  hasMoreReplies?: boolean;
  isLoadingReplies?: boolean;
  onLoadMoreReplies?: () => void;
  onNavigateReplies?: (target: ThreadPostTarget) => Promise<ThreadJump | null>;
  /** Reply id the incoming link addressed; scrolled to and marked once posts render. */
  focusReplyId?: string | null;
  onContinueToReply?: (replyId: string) => void;
  /** Reports that the anchor was applied, so re-renders do not scroll again. */
  onFocusHandled?: () => void;
}

export function ThreadPanel({
  topic,
  feedHref,
  feedContext,
  replies,
  repliesTotal,
  tenantId,
  tenantSlug,
  quoteViewerReady = false,
  quoteViewerToken = '',
  onMarkRead,
  isMarkingRead = false,
  hasMoreReplies = false,
  isLoadingReplies = false,
  onLoadMoreReplies,
  onNavigateReplies,
  focusReplyId = null,
  onContinueToReply,
  onFocusHandled,
}: ThreadPanelProps) {
  const forum = useTranslations('Forum');
  const { openReply } = useComposer();
  const memberCards = useContext(MemberCardContext);
  const layoutKey = useForumLayoutRevision() ?? undefined;
  const navigation = useThreadNavigation({
    scopeKey: topic?.id ?? '', replies, layoutKey,
    hasMore: hasMoreReplies, loadReplies: onNavigateReplies,
  });

  const postNumbers = forumThreadPostNumbers(replies);
  const focusReplyMissing = focusReplyId !== null && !replies.some((reply) => reply.id === focusReplyId);
  useEffect(() => {
    if (focusReplyId && focusForumReplyPost(focusReplyId, navigation.postsRef.current)) {
      onFocusHandled?.();
    }
  }, [focusReplyId, replies, navigation.postsRef, onFocusHandled]);

  if (!topic) {
    return (
      <aside className="rounded-[1.75rem] border border-dashed border-border p-8 text-center xl:sticky xl:top-6 xl:self-start">
        <h3 className="text-lg font-semibold text-card-foreground">{forum('openAThread')}</h3>
        <p className="mt-2 text-sm text-muted-foreground">
          {forum('openAThreadHint')}
        </p>
      </aside>
    );
  }

  const canReply = canReplyToTopic(topic);

  return (
    <aside className="grid min-w-0 content-start gap-3 xl:self-start">
      {/* The preview column is narrow even on desktop. Keep controls above the posts. */}
      <TimelineScroller
        currentPost={navigation.currentPost}
        totalPosts={threadPostTotal(replies.length, repliesTotal, hasMoreReplies)}
        pendingPost={navigation.pendingPost}
        postUnavailable={navigation.postUnavailable}
        onJumpToPost={navigation.jumpToPost}
        isNavigating={navigation.isNavigating || isLoadingReplies}
        compact
      />
      <div ref={navigation.postsRef} className="min-w-0 space-y-4 rounded-[1.75rem] border border-border bg-card p-4 shadow-sm overflow-hidden">
        {/* Topic Header & Meta */}
        <div data-thread-post-number={1} tabIndex={-1} className="scroll-mt-24 space-y-3">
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

          <div>
            <h3 className="text-2xl font-semibold text-card-foreground [overflow-wrap:anywhere]">
              {topic.title}
            </h3>
            <p className="mt-1 text-xs text-muted-foreground [overflow-wrap:anywhere]" dir="ltr">
              t/{topic.slug}
            </p>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
            <AuthorBadge authorId={topic.authorId} />

            <div className="flex min-w-0 flex-wrap items-center gap-2">
              {onMarkRead && (
                <button
                  type="button"
                  onClick={() => onMarkRead(topic.id)}
                  disabled={isMarkingRead}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-primary/30 bg-primary/5 px-3 py-1.5 text-xs font-semibold text-primary transition hover:bg-primary/10 disabled:opacity-50"
                >
                  <CheckCheck className="h-3.5 w-3.5" />
                  {isMarkingRead ? forum('markingRead') : forum('markRead')}
                </button>
              )}

              {canReply ? (
                <button
                  type="button"
                  onClick={() => openReply({ topicId: topic.id, topicTitle: topic.title })}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-primary px-3.5 py-1.5 text-xs font-semibold text-primary-foreground shadow-xs transition hover:bg-primary/90"
                >
                  <MessageSquare className="h-3.5 w-3.5" />
                  {forum('reply')}
                </button>
              ) : <span className="text-xs text-muted-foreground">{forum('repliesClosed')}</span>}
            </div>
          </div>

          <ForumTopicCoverBanner url={topic.coverUrl} />

          {/* Opening post body */}
          <div
            data-forum-post
            data-forum-quote-body
            data-target-kind="TOPIC"
            data-target-id={topic.id}
            data-content-locale={topic.effectiveLocale}
            data-quote-revision-id={topic.quoteRevisionId ?? undefined}
              data-quote-document={JSON.stringify(topic.body.document)}
              data-quote-title={topic.title}
            data-author-handle={topic.authorId ? memberCards.get(topic.authorId)?.profile.handle : undefined}
            className="scroll-mt-24 rounded-2xl border border-border/80 bg-background/60 p-3"
          >
            <RichTextHtml
              view={topic.body}
              contentLocale={topic.effectiveLocale}
              className="richtext text-sm leading-7 text-foreground"
            />
          </div>

          <SavedForumQuotes
            key={JSON.stringify([topic.id, topic.quoteRevisionId, topic.effectiveLocale, tenantId, tenantSlug, quoteViewerToken])}
            references={topic.savedQuotes}
            tenantId={tenantId} tenantSlug={tenantSlug} ready={quoteViewerReady} token={quoteViewerToken}
          />

          {/* Tags */}
          <TopicTags terms={topic.tagTerms} feedHref={feedHref} locale={topic.effectiveLocale} />
          <TopicSolutionLink topic={topic} replies={replies} feedContext={feedContext} />
        </div>

        {/* Replies Section */}
        <div data-forum-thread-replies="" className="space-y-3 pt-2">
          {focusReplyMissing && focusReplyId && (hasMoreReplies ? (
            <button type="button" disabled={isLoadingReplies}
              onClick={() => onContinueToReply?.(focusReplyId)}
              className="rounded-xl border border-border px-4 py-2 text-sm disabled:opacity-60">
              {forum('continueToLinkedPost')}
            </button>
          ) : (
            <p role="status" className="rounded-xl border border-dashed border-border px-4 py-2 text-center text-xs text-muted-foreground">
              {forum('linkedPostUnavailable')}
            </p>
          ))}
          <div className="flex items-center justify-between border-t border-border pt-4">
            <h4 className="text-sm font-semibold text-foreground">{forum('replies')}</h4>
            <span className="text-xs text-muted-foreground">
              {repliesTotal} {forum('total')}
            </span>
          </div>

          {replies.length === 0 ? (
            <p className="rounded-xl border border-dashed border-border p-5 text-center text-xs text-muted-foreground">
              {canReply ? forum('noRepliesYet') : forum('repliesClosed')}
            </p>
          ) : (
            <div data-forum-reply-list="" className="space-y-3">
              {replies.map((reply, index) => {
                const permalink = forumReplyHref(topic, reply.id);
                return <article
                  key={reply.id}
                  id={threadReplyAnchor(reply.id)}
                  tabIndex={-1}
                  data-forum-post
                  data-thread-post-number={index + 2}
                  data-target-kind="REPLY"
                  data-target-id={reply.id}
                  data-content-locale={reply.effectiveLocale}
                  data-quote-revision-id={reply.quoteRevisionId ?? undefined}
                    data-quote-document={JSON.stringify(reply.content.document)}
                  data-author-handle={reply.authorId ? memberCards.get(reply.authorId)?.profile.handle : undefined}
                        className="scroll-mt-24 rounded-[1.25rem] border border-border bg-card p-3 transition hover:border-border/80 target:ring-2 target:ring-primary/40 data-[focused=true]:border-primary/60 data-[focused=true]:ring-2 data-[focused=true]:ring-primary/40"
                >
                  <div className="flex flex-wrap items-center justify-between gap-3">
                    <AuthorBadge authorId={reply.authorId} />

                    <div className="flex items-center gap-2">
                      {permalink ? (
                        <a href={permalink} title={forum('replyPermalink')}
                          className="text-xs text-muted-foreground hover:underline">#{index + 2}</a>
                      ) : <span className="text-xs text-muted-foreground">#{index + 2}</span>}
                      {canReply && (
                        <button
                          type="button"
                          onClick={() => openReply({
                            topicId: topic.id,
                            topicTitle: topic.title,
                            parentReplyId: reply.id,
                          })}
                          className="rounded-lg p-1 text-muted-foreground transition hover:bg-muted hover:text-foreground"
                          title={forum('replyToMessage')}
                        >
                          <ReplyIcon className="h-3.5 w-3.5" />
                        </button>
                      )}
                    </div>
                  </div>

                  <AcceptedAnswerBadge accepted={reply.isSolution} />
                  <ThreadParentLink parentId={reply.parentReplyId} postNumbers={postNumbers} />
                  <div data-forum-quote-body className="mt-3">
                    <RichTextHtml
                      view={reply.content}
                      contentLocale={reply.effectiveLocale}
                      className="richtext text-sm leading-6 text-foreground"
                    />
                  </div>
                  <SavedForumQuotes
                    key={JSON.stringify([reply.id, reply.quoteRevisionId, reply.effectiveLocale, tenantId, tenantSlug, quoteViewerToken])}
                    references={reply.savedQuotes}
                    tenantId={tenantId} tenantSlug={tenantSlug} ready={quoteViewerReady} token={quoteViewerToken}
                  />
                </article>;
              })}
            </div>
          )}
          {navigation.navigationIncomplete && (
            <ThreadEndContinuation busy={navigation.isNavigating || isLoadingReplies}
              onResume={() => void navigation.jumpToPost('last')} />
          )}
          {hasMoreReplies && onLoadMoreReplies && (
            <button
              type="button"
              onClick={onLoadMoreReplies}
              disabled={isLoadingReplies}
              className="w-full rounded-xl border border-border bg-background px-4 py-2 text-xs font-semibold text-foreground transition hover:bg-muted disabled:opacity-50"
            >
              {isLoadingReplies ? forum('loading') : forum('loadMoreReplies')}
            </button>
          )}
          {(replies.length > 0 || hasMoreReplies) && (
            <button type="button" disabled={navigation.isNavigating || isLoadingReplies}
              onClick={() => navigation.jumpToPost(1)}
              className="text-xs text-muted-foreground hover:underline disabled:opacity-50">
              {forum('jumpToBeginning')}
            </button>
          )}
        </div>
      </div>
    </aside>
  );
}
