'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import { useCallback, useMemo, useState } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import type { GqlOpts } from '../api/pages';
import {
  builderUrlForPage,
  pageAdminPermissions,
  listPages,
  listPageLayoutKeys,
  listPageStarters,
  storefrontUrlForPage
} from '../api/pages';
import { builderUrlForLayoutAssignment, builderUrlForLayoutUsage } from '../api/urls';
import { PageActions } from '../components/page-actions';
import { StarterCatalogManager } from '../components/starter-catalog-manager';

const PAGES_PER_PAGE = 50;

interface PagesPageProps {
  expectedSessionId?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
  /** Origin of the Rust (FFA/Leptos) admin that owns the visual builder UI. */
  builderBaseUrl?: string | null;
  /** Storefront base URL for "View live" links of published pages. */
  storefrontBaseUrl?: string | null;
  locale?: string;
}

/**
 * Pages management surface for the classic Next admin. It consumes exactly the
 * GraphQL the Rust FFA admin's transport consumes; the visual editor remains
 * module-owned UI of `rustok-pages-admin` and is reached through "Open in
 * builder" deep links instead of a second editor implementation.
 */
export default function PagesPage({
  expectedSessionId,
  tenantSlug,
  tenantId,
  builderBaseUrl,
  storefrontBaseUrl,
  locale = 'en'
}: PagesPageProps) {
  const t = useTranslations('pages');
  const [page, setPage] = useState(1);
  const [unpublishedOnly, setUnpublishedOnly] = useState(false);
  const opts = useMemo<GqlOpts>(
    () => ({ expectedSessionId, tenantSlug, tenantId }),
    [expectedSessionId, tenantSlug, tenantId]
  );
  const load = useCallback(async () => {
    if (!opts.expectedSessionId || !opts.tenantSlug || !opts.tenantId) {
      throw new Error('Sign in to manage pages.');
    }
    return listPages({ locale, page, perPage: PAGES_PER_PAGE, hasUnpublishedEdits: unpublishedOnly }, opts);
  }, [opts, locale, page, unpublishedOnly]);
  const loadCatalog = useCallback(async () => {
    if (!opts.expectedSessionId || !opts.tenantSlug || !opts.tenantId) {
      throw new Error('Sign in to manage pages.');
    }
    return Promise.allSettled([
      listPageStarters(opts),
      listPageLayoutKeys(locale, opts),
      pageAdminPermissions(opts)
    ]);
  }, [opts, locale]);
  const { result, reload: reloadList } = useAdminQuery(load);
  const { result: catalogResult, reload: reloadCatalog } = useAdminQuery(loadCatalog);
  const reload = useCallback(() => {
    reloadList();
    reloadCatalog();
  }, [reloadList, reloadCatalog]);

  const items = result.status === 'ready' ? result.data.items : [];
  const total = result.status === 'ready' ? result.data.total : 0;
  const lastPage = Math.max(1, Math.ceil(total / PAGES_PER_PAGE));
  const [catalog, layouts, access] =
    catalogResult.status === 'ready' ? catalogResult.data : [];
  const starters = catalog?.status === 'fulfilled' ? catalog.value : [];
  const layoutKeys = layouts?.status === 'fulfilled' ? layouts.value : [];
  const permissions = access?.status === 'fulfilled' ? access.value : undefined;
  const canManageStarters = permissions?.manage === true;
  const starterError = catalog ? readError(catalog, 'Failed to load starters') : null;
  const layoutError = layouts ? readError(layouts, 'Failed to load layouts') : null;

  return (
    <section>
      <h1>Pages</h1>
      {catalogResult.status === 'ready' ? (
        <PageActions opts={opts} onChanged={reload} locale={locale} starters={starters} starterError={starterError} layoutKeys={layoutKeys} layoutError={layoutError} />
      ) : null}
      {canManageStarters ? <StarterCatalogManager opts={opts} builderBaseUrl={builderBaseUrl} onChanged={reload} starters={starters} error={starterError} /> : null}
      <label className='my-3 flex items-center gap-2'>
        <input
          type='checkbox'
          checked={unpublishedOnly}
          onChange={(event) => {
            setUnpublishedOnly(event.currentTarget.checked);
            setPage(1);
          }}
        />
        {t('list.unpublished')}
      </label>
      {result.status === 'loading' ? (
        <p role='status'>{t('list.loading')}</p>
      ) : result.status === 'error' ? (
        <p role='alert'>Pages could not be loaded: {result.message}</p>
      ) : items.length === 0 ? (
        <p role='status'>{t(total > 0 ? 'list.emptyPage' : unpublishedOnly ? 'list.noDraftMatches' : 'list.empty')}</p>
      ) : (
        <table>
          <thead>
            <tr>
              <th>Title</th>
              <th>Slug</th>
              <th>Status</th>
              <th>Template</th>
              <th>Updated</th>
              <th>Builder</th>
              <th>Storefront</th>
              <th>Actions</th>
            </tr>
          </thead>
          <tbody>
            {items.map((page) => (
              <tr key={page.id}>
                <td>{page.title ?? page.slug ?? page.id}</td>
                <td>{page.slug ?? '—'}</td>
                <td>
                  <span
                    className={
                      page.status === 'published'
                        ? 'inline-flex items-center rounded-full bg-emerald-100 px-2 py-0.5 text-xs font-medium text-emerald-800'
                        : page.status === 'draft'
                          ? 'inline-flex items-center rounded-full bg-amber-100 px-2 py-0.5 text-xs font-medium text-amber-800'
                          : 'inline-flex items-center rounded-full bg-zinc-100 px-2 py-0.5 text-xs font-medium text-zinc-800'
                    }
                  >
                    {page.status}
                  </span>
                </td>
                <td>
                  {page.template}
                  {builderBaseUrl && permissions?.update && (page.status !== 'published' || permissions.publish) ? (
                    <div><a className='underline' href={builderUrlForLayoutAssignment(builderBaseUrl, page.id, locale)} target='_blank' rel='noopener noreferrer'>
                      {t('layout.changeAssignment')}
                    </a></div>
                  ) : null}
                  {canManageStarters && builderBaseUrl && page.status === 'published' && page.effectiveLocale ? (
                    <div><a className='underline' href={builderUrlForLayoutUsage(builderBaseUrl, page.template || 'default', page.effectiveLocale)} target='_blank' rel='noopener noreferrer'>
                      {t('layout.publicationUsage')}
                    </a></div>
                  ) : null}
                </td>
                <td>{page.updatedAt}</td>
                <td>
                  {builderBaseUrl ? (
                    <a
                      href={builderUrlForPage(builderBaseUrl, page.id, page.effectiveLocale)}
                      target='_blank'
                      rel='noreferrer'
                    >
                      Open in builder
                    </a>
                  ) : (
                    '—'
                  )}
                </td>
                <td>
                  <StorefrontLink
                    href={
                      storefrontBaseUrl && page.slug
                        ? storefrontUrlForPage(
                            storefrontBaseUrl,
                            page.slug,
                            page.effectiveLocale ?? locale,
                            page.status
                          )
                        : null
                    }
                  />
                </td>
                <td>
                  <PageActions
                    opts={opts}
                    onChanged={reload}
                    pageId={page.id}
                    version={page.version}
                    status={page.status}
                    locale={locale}
                    canManageStarters={canManageStarters}
                    replacementLocale={page.effectiveLocale}
                    starters={starters}
                    starterError={starterError}
                  />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {result.status === 'ready' && (page > 1 || page < lastPage) ? (
        <nav className='my-3 flex gap-3' aria-label={t('list.pagination')}>
          <button type='button' disabled={page <= 1}
            onClick={() => setPage(Math.min(page - 1, lastPage))}>{t('list.previous')}</button>
          <button type='button' disabled={page >= lastPage}
            onClick={() => setPage(page + 1)}>{t('list.next')}</button>
        </nav>
      ) : null}
      <p>
        Publishing uses the builder&apos;s reviewed publish flow and is not
        offered here on purpose.
      </p>
    </section>
  );
}

/**
 * "View live" link of a published page. A page that is not published has no
 * storefront URL; its working copy is previewed in the builder.
 */
function StorefrontLink({ href }: { href: string | null }) {
  if (!href) {
    return <>—</>;
  }
  return (
    <a href={href} target='_blank' rel='noreferrer'>
      View live
    </a>
  );
}

function readError(result: PromiseSettledResult<unknown>, fallback: string) {
  if (result.status === 'fulfilled') return null;
  return result.reason instanceof Error ? result.reason.message : fallback;
}
