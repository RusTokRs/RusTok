import { Suspense } from "react";
import { PublishedSectionHome } from "@rustok/pages-frontend";
import { storefrontGraphql } from "@/shared/lib/graphql.server";
import { getSectionIndexHref } from "@/features/section-home/routes";
import type { Metadata } from 'next';
import { notFound, redirect } from 'next/navigation';
import { cookies } from 'next/headers';
import { ADMIN_TENANT_KEY, ADMIN_TOKEN_KEY } from '@/shared/lib/auth';

import {
  TopicDetailView,
  fetchStorefrontTopic,
  fetchStorefrontReplies,
  forumFeedReturnHref,
  forumTopicFeedHref,
  normalizeForumFeedTab,
  normalizeForumQueryUuid,
  normalizeForumSearch,
  normalizeForumTagId,
  resolveStorefrontTopicRoute,
} from '@rustok/forum-frontend';
import { getStorefrontTenantId, getStorefrontTenantSlug } from '@/shared/api/modules';

// This route reads per-request audience data. Never put personalized topic
// bodies into the public prerender cache or pass credentials to client props.
export const dynamic = 'force-dynamic';

interface TopicPageProps {
  params: Promise<{ locale: string; slug: string[] }>;
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}

async function resolveTopicId(
  locale: string,
  slugParts: string[],
  tenantId?: string | null,
  tenantSlug?: string | null,
  token?: string
): Promise<{ topicId: string | null; shouldRedirectTo?: string }> {
  if (slugParts.length === 2) {
    const [shortId, slug] = slugParts;
    const decision = await resolveStorefrontTopicRoute({
      tenantId: tenantId ?? undefined,
      tenantSlug: tenantSlug ?? undefined,
      token,
      locale,
      shortId,
      slug,
    }, storefrontGraphql);

    if (decision?.disposition === 'REDIRECT' && decision.canonical?.path) {
      return { topicId: decision.canonical.topicId, shouldRedirectTo: decision.canonical.path };
    }

    if (decision?.disposition === 'CANONICAL' && decision.canonical?.topicId && decision.canonical.path) {
      const requestedPath = `/${locale}/forum/t/${shortId}/${slug}`;
      return {
        topicId: decision.canonical.topicId,
        shouldRedirectTo: decision.canonical.path !== requestedPath ? decision.canonical.path : undefined,
      };
    }

    // Missing, hidden, and gone are terminal route decisions. Never turn
    // a denied route into a different read using its first path segment.
    return { topicId: null };
  }

  // The explicitly supported UUID compatibility path is exactly one segment.
  // A short identity without its slug is not an owner-supported route.
  const singlePart = slugParts.length === 1 ? slugParts[0] : undefined;
  if (singlePart && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(singlePart)) {
    return { topicId: singlePart };
  }

  return { topicId: null };
}

export async function generateMetadata({ params }: TopicPageProps): Promise<Metadata> {
  const { locale, slug } = await params;
  const tenantSlug = getStorefrontTenantSlug();
  const tenantId = getStorefrontTenantId();

  const { topicId } = await resolveTopicId(locale, slug, tenantId, tenantSlug);

  if (!topicId) {
    return {
      title: 'Topic | Forum | RusToK',
    };
  }

  const topic = await fetchStorefrontTopic({
    tenantId: tenantId ?? undefined,
    tenantSlug: tenantSlug ?? undefined,
    topicId,
    locale,
  }, storefrontGraphql);

  if (!topic) {
    return {
      title: 'Topic Not Found | Forum | RusToK',
    };
  }

  const description =
    topic.bodyPlainText?.trim().slice(0, 160) || 'Community forum discussion thread';

  return {
    title: `${topic.title} | Forum | RusToK`,
    description,
    openGraph: {
      title: topic.title,
      description,
      type: 'article',
    },
  };
}

export default async function ForumTopicPage({ params, searchParams }: TopicPageProps) {
  const { locale, slug } = await params;
  // `?reply=<uuid>` is appended to this route by the forum search projection so a result points at
  // one post; the view validates the id and resolves the anchor.
  const query = await searchParams;
  const replyParam = typeof query.reply === 'string' ? query.reply : null;
  const categoryFilters = {
    tag: normalizeForumTagId(typeof query.feedTag === 'string' ? query.feedTag : undefined),
    search: normalizeForumSearch(typeof query.feedSearch === 'string' ? query.feedSearch : undefined),
    tab: normalizeForumFeedTab(typeof query.feedTab === 'string' ? query.feedTab : undefined),
  };
  const feedContext = {
    category: normalizeForumQueryUuid(typeof query.feedCategory === 'string' ? query.feedCategory : undefined),
    ...categoryFilters,
  };
  const tenantSlug = getStorefrontTenantSlug();
  const tenantId = getStorefrontTenantId();
  const cookieStore = await cookies();
  const cookieTenant = cookieStore.get(ADMIN_TENANT_KEY)?.value ?? 'demo';
  const token = !tenantSlug || cookieTenant === tenantSlug
    ? cookieStore.get(ADMIN_TOKEN_KEY)?.value
    : undefined;

  const { topicId, shouldRedirectTo } = await resolveTopicId(
    locale,
    slug,
    tenantId,
    tenantSlug,
    token
  );

  if (shouldRedirectTo) {
    // Keep the addressed post: a canonical redirect that drops the query silently loses the
    // anchor, and the reader lands at the top of a long thread.
    const target = replyParam
      ? `${shouldRedirectTo}?reply=${encodeURIComponent(replyParam)}`
      : shouldRedirectTo;
    redirect(forumTopicFeedHref(target, feedContext));
  }

  if (!topicId) {
    notFound();
  }

  const [topic, repliesData] = await Promise.all([
    fetchStorefrontTopic({
      tenantId: tenantId ?? undefined,
      tenantSlug: tenantSlug ?? undefined,
      token,
      topicId,
      locale,
    }, storefrontGraphql),
    fetchStorefrontReplies({
      tenantId: tenantId ?? undefined,
      tenantSlug: tenantSlug ?? undefined,
      token,
      topicId,
      locale,
    }, storefrontGraphql),
  ]);

  if (!topic) {
    notFound();
  }

  const indexHref = await getSectionIndexHref("forum", locale);
  const workspace = (
    <TopicDetailView
      tenantId={tenantId}
      tenantSlug={tenantSlug}
      locale={locale}
      indexHref={indexHref}
      returnHref={forumFeedReturnHref(indexHref, feedContext)}
      categoryFilters={categoryFilters}
      feedCategory={feedContext.category}
      topicId={topic.id}
      initialTopic={topic}
      initialReplies={repliesData.items}
      initialRepliesTotal={topic.replyCount}
      initialRepliesCursor={repliesData.nextCursor}
      focusReplyId={replyParam}
    />
  );
  return (
    <main className="min-h-screen bg-background py-8">
      <div className="mx-auto max-w-7xl px-4 sm:px-6 lg:px-8">
        <Suspense fallback={null}>
          <PublishedSectionHome section="FORUM_TOPIC" locale={locale} tenantSlug={tenantSlug}
            forumWorkspace={workspace} />
        </Suspense>
      </div>
    </main>
  );
}
