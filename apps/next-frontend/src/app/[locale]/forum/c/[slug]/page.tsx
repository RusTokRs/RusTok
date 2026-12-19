import { cookies } from 'next/headers';
import { notFound, permanentRedirect } from 'next/navigation';
import { forumCategoryHref, forumFeedTabHref, forumSearchHref, forumTagHref, normalizeForumFeedTab, normalizeForumSearch, normalizeForumTagId, resolveStorefrontCategoryRoute } from '@rustok/forum-frontend';
import { renderForumIndex } from '@/features/section-home/forum-index';
import { getStorefrontTenantId, getStorefrontTenantSlug } from '@/shared/api/modules';
import { ADMIN_TENANT_KEY, ADMIN_TOKEN_KEY } from '@/shared/lib/auth';
import { storefrontGraphql } from '@/shared/lib/graphql.server';
import { cleanStorefrontHref } from '@/shared/locale/public-path';
import { readStorefrontLocaleMode } from '@/shared/locale/read-storefront-mode';

export const dynamic = 'force-dynamic';

export default async function ForumCategoryPage({ params, searchParams }: {
  params: Promise<{ locale: string; slug: string }>;
  searchParams: Promise<{ tag?: string | string[]; search?: string | string[]; tab?: string | string[] }>;
}) {
  const [{ locale, slug }, { tag, search, tab }] = await Promise.all([params, searchParams]);
  const tagId = normalizeForumTagId(typeof tag === 'string' ? tag : undefined);
  const query = normalizeForumSearch(typeof search === 'string' ? search : undefined);
  const activeTab = normalizeForumFeedTab(typeof tab === 'string' ? tab : undefined);
  const tenantSlug = getStorefrontTenantSlug();
  const jar = await cookies();
  const token = !tenantSlug || (jar.get(ADMIN_TENANT_KEY)?.value ?? 'demo') === tenantSlug
    ? jar.get(ADMIN_TOKEN_KEY)?.value
    : undefined;
  const decision = await resolveStorefrontCategoryRoute({
    tenantId: getStorefrontTenantId() ?? undefined,
    tenantSlug: tenantSlug ?? undefined,
    token, locale, slug,
  }, storefrontGraphql);
  if (!decision) notFound();

  const { canonical, disposition } = decision;
  const href = forumCategoryHref(canonical.locale, canonical.slug);
  if (!canonical.categoryId || !href || canonical.path !== href ||
      (disposition !== 'CANONICAL' && disposition !== 'REDIRECT')) {
    throw new Error('Invalid forum category route decision.');
  }
  if (disposition === 'REDIRECT' || href !== forumCategoryHref(locale, slug)) {
    const mode = await readStorefrontLocaleMode();
    const target = forumFeedTabHref(forumSearchHref(forumTagHref(href, tagId), query), activeTab);
    permanentRedirect(mode === 'shopper' ? cleanStorefrontHref(target, locale) : target);
  }

  return renderForumIndex(locale, { category: canonical.categoryId, tag: tagId, search: query, tab: activeTab });
}
