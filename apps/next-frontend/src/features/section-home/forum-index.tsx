import { Suspense, type ReactNode } from 'react';
import { PublishedSectionHome } from '@rustok/pages-frontend';
import { ForumSection, normalizeForumFeedTab, normalizeForumQueryUuid, normalizeForumSearch } from '@rustok/forum-frontend';
import { getStorefrontTenantId, getStorefrontTenantSlug } from '@/shared/api/modules';
import { getSectionIndexHref, type SectionQuery } from './routes';

export async function renderForumIndex(locale: string, resolvedSearchParams: SectionQuery, languageLinks?: ReactNode) {
  const tenantSlug = getStorefrontTenantSlug();
  const tenantId = getStorefrontTenantId();

  const category =
    typeof resolvedSearchParams.category === 'string'
      ? resolvedSearchParams.category
      : null;
  const topic =
    typeof resolvedSearchParams.topic === 'string'
      ? resolvedSearchParams.topic
      : null;
  const view =
    resolvedSearchParams.view === 'categories' ? 'categories' : 'topics';
  const reply =
    typeof resolvedSearchParams.reply === 'string'
      ? resolvedSearchParams.reply
      : null;

  const tagId = typeof resolvedSearchParams.tag === 'string' ? resolvedSearchParams.tag : null;
  const search = normalizeForumSearch(typeof resolvedSearchParams.search === 'string' ? resolvedSearchParams.search : undefined);
  const tab = normalizeForumFeedTab(typeof resolvedSearchParams.tab === 'string' ? resolvedSearchParams.tab : undefined);
  const isBaseView = !['category', 'topic', 'reply', 'tag', 'view', 'search', 'tab', 'page']
    .some((key) => Object.hasOwn(resolvedSearchParams, key));

  return (
    <main className="min-h-screen bg-background py-8">
      <div className="mx-auto max-w-7xl space-y-6 px-4 sm:px-6 lg:px-8">
        {languageLinks}
        {normalizeForumQueryUuid(category ?? undefined) && (
          <Suspense fallback={null}>
            <PublishedSectionHome section="FORUM_CATEGORY" locale={locale} tenantSlug={tenantSlug} />
          </Suspense>
        )}
        <ForumSection
          key={JSON.stringify([locale, category, topic, reply, tagId, search, tab, view])}
          tenantId={tenantId}
          tenantSlug={tenantSlug}
          locale={locale}
          indexHref={await getSectionIndexHref("forum", locale)}
          initialCategoryId={category}
          initialTopicId={topic}
          initialReplyId={reply}
          initialTagId={tagId}
          initialSearch={search}
          initialTab={tab}
          initialView={view}
          sectionHome={isBaseView ? (
            <Suspense fallback={null}>
              <PublishedSectionHome section="FORUM" locale={locale} tenantSlug={tenantSlug} />
            </Suspense>
          ) : undefined}
        />
      </div>
    </main>
  );
}
