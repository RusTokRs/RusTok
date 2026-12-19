import { cookies } from 'next/headers';
import { notFound, permanentRedirect } from 'next/navigation';
import { forumCategoryHref, resolveStorefrontCategoryRoute } from '@rustok/forum-frontend';
import { renderForumIndex } from '@/features/section-home/forum-index';
import { getStorefrontTenantId, getStorefrontTenantSlug } from '@/shared/api/modules';
import { ADMIN_TENANT_KEY, ADMIN_TOKEN_KEY } from '@/shared/lib/auth';
import { storefrontGraphql } from '@/shared/lib/graphql.server';
import { cleanStorefrontHref } from '@/shared/locale/public-path';
import { readStorefrontLocaleMode } from '@/shared/locale/read-storefront-mode';

export const dynamic = 'force-dynamic';

export default async function ForumCategoryPage({ params }: {
  params: Promise<{ locale: string; slug: string }>;
}) {
  const { locale, slug } = await params;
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
    permanentRedirect(mode === 'shopper' ? cleanStorefrontHref(href, locale) : href);
  }

  return renderForumIndex(locale, { category: canonical.categoryId });
}
