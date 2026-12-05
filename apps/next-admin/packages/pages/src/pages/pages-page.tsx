'use client';

import { useCallback, useMemo } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import type { GqlOpts } from '../api/pages';
import {
  builderUrlForPage,
  canManagePageStarters,
  listPages,
  listPageLayoutKeys,
  listPageStarters,
  storefrontUrlForPage
} from '../api/pages';
import { PageActions } from '../components/page-actions';
import { StarterCatalogManager } from '../components/starter-catalog-manager';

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
  const opts = useMemo<GqlOpts>(
    () => ({ expectedSessionId, tenantSlug, tenantId }),
    [expectedSessionId, tenantSlug, tenantId]
  );
  const load = useCallback(async () => {
    if (!opts.expectedSessionId || !opts.tenantSlug || !opts.tenantId) {
      throw new Error('Sign in to manage pages.');
    }
    return Promise.allSettled([
      listPages({ locale, page: 1, perPage: 50 }, opts),
      listPageStarters(opts),
      listPageLayoutKeys(locale, opts),
      canManagePageStarters(opts)
    ]);
  }, [opts, locale]);
  const { result, reload } = useAdminQuery(load);
  if (result.status === 'loading') return <p role='status'>Loading pages…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;

  const [pages, catalog, layouts, access] = result.data;
  const items = pages.status === 'fulfilled' ? pages.value.items : [];
  const starters = catalog.status === 'fulfilled' ? catalog.value : [];
  const layoutKeys = layouts.status === 'fulfilled' ? layouts.value : [];
  const canManageStarters = access.status === 'fulfilled' && access.value;
  const loadError = readError(pages, 'Failed to load pages');
  const starterError = readError(catalog, 'Failed to load starters');
  const layoutError = readError(layouts, 'Failed to load layouts');

  return (
    <section>
      <h1>Pages</h1>
      <PageActions opts={opts} onChanged={reload} locale={locale} starters={starters} starterError={starterError} layoutKeys={layoutKeys} layoutError={layoutError} />
      {canManageStarters ? <StarterCatalogManager opts={opts} onChanged={reload} starters={starters} error={starterError} /> : null}
      {loadError ? (
        <p role='alert'>Pages could not be loaded: {loadError}</p>
      ) : items.length === 0 ? (
        <p>No pages yet. Create the first draft above.</p>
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
                <td>{page.template}</td>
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
                  />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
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
