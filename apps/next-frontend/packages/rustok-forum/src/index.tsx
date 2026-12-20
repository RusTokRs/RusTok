import { registerStorefrontModule } from '@/modules/registry';
import { ForumSection } from './components/forum-section';

export type {
  ForumCategoryListItem,
  StorefrontForumCategoryRouteResolution,
  ForumTopicListItem,
  ForumTopicDetail,
  ForumReplyDetail,
  ForumMemberCard,
  ForumQuoteReference,
  ForumQuoteContentPreview,
  CreateForumReplyWithQuotesInput,
  CreateForumTopicWithQuotesInput,
} from './api/forum';

export {
  fetchStorefrontCategories,
  fetchStorefrontTopics,
  fetchStorefrontTopic,
  fetchStorefrontReplies,
  fetchForumMemberCards,
  fetchStorefrontQuoteContent,
  markForumTopicRead,
  createForumReply,
  createForumTopic,
  resolveStorefrontTopicRoute,
  resolveStorefrontCategoryRoute,
} from './api/forum';

export { ForumSection } from './components/forum-section';
export { Composer } from './components/composer';
export { QuoteTooltip } from './components/quote-tooltip';
export { TimelineScroller } from './components/timeline-scroller';
export { CategoryRail } from './components/category-rail';
export { TopicFeed } from './components/topic-feed';
export { ThreadPanel } from './components/thread-panel';
export { CategoryOverview } from './components/category-overview';
export { TopicStatusLabel } from './components/topic-status-label';
export { TopicDetailView } from './components/topic-detail-view';
export { AuthorBadge, MemberCardProvider } from './components/member-card';
export { ComposerProvider, useComposer } from './context/composer-context';

registerStorefrontModule({
  id: 'forum-discussions',
  moduleSlug: 'forum',
  slot: 'home:afterHero',
  order: 30,
  render: ({ tenantId, tenantSlug, locale, searchParams }) => (
    <ForumSection
      tenantId={tenantId}
      tenantSlug={tenantSlug}
      locale={locale}
      initialCategoryId={typeof searchParams.category === 'string' ? searchParams.category : null}
      initialTopicId={typeof searchParams.topic === 'string' ? searchParams.topic : null}
      initialTagId={typeof searchParams.tag === 'string' ? searchParams.tag : null}
      initialReplyId={typeof searchParams.reply === 'string' ? searchParams.reply : null}
      initialSearch={typeof searchParams.search === 'string' ? searchParams.search : null}
      initialTab={typeof searchParams.tab === 'string' ? searchParams.tab : null}
      initialView={searchParams.view === 'categories' ? 'categories' : 'topics'}
    />
  ),
});

export { forumCategoryHref, forumFeedReturnHref, forumFeedTabHref, forumSearchHref, forumTagHref, forumTopicFeedHref, normalizeForumFeedTab, normalizeForumQueryUuid, normalizeForumSearch, normalizeForumTagId } from './components/category-route';
