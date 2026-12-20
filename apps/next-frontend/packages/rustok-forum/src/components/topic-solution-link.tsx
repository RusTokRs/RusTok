'use client';

import { useTranslations } from '@rustok/next-fluent';
import type { ForumReplyDetail, ForumTopicDetail } from '../api/forum';
import { forumReplyHref, forumTopicFeedHref, type ForumFeedContext } from './category-route';
import { isForumReplyId } from './reply-anchor';
import { threadReplyAnchor } from './thread-outline';

export function TopicSolutionLink({ topic, replies, feedContext }: {
  topic: ForumTopicDetail;
  replies: readonly ForumReplyDetail[];
  feedContext: ForumFeedContext;
}) {
  const forum = useTranslations('Forum');
  if (!isForumReplyId(topic.solutionReplyId)) return null;
  const solutionId = topic.solutionReplyId.toLowerCase();
  const solutionRoute = forumReplyHref(topic, solutionId);
  const href = replies.some(reply => reply.id === solutionId)
    ? `#${threadReplyAnchor(solutionId)}`
    : solutionRoute ? forumTopicFeedHref(solutionRoute, feedContext) : undefined;
  if (!href) return null;
  return (
    <a href={href} className="inline-flex rounded-full border border-primary/30 px-3 py-1 text-xs font-medium text-primary hover:underline">
      {forum('jumpToSolution')}
    </a>
  );
}
