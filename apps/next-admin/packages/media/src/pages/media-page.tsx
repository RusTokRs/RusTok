'use client';

import { useCallback, useMemo, useState } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { DataTablePaginationBar, DataTableStatic } from '@/widgets/data-table';
import type { GqlOpts } from '../api/media';
import { formatBytes, listMedia, mediaUsage } from '../api/media';
import { MediaActions } from '../components/media-actions';
import { isMediaPublicUrl } from '../components/media-image-candidates';

const PAGE_SIZE = 24;

interface MediaPageProps {
  expectedSessionId?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
}

/**
 * Media library surface for the classic Next admin, consuming the same
 * rustok-media GraphQL as the Rust FFA admin. Uploads stay with the owning
 * modules' flows; this surface lists, inspects, and deletes tenant assets
 * (the same assets page-builder images reference).
 */
export default function MediaPage({
  expectedSessionId,
  tenantSlug,
  tenantId
}: MediaPageProps) {
  const opts = useMemo<GqlOpts>(
    () => ({ expectedSessionId, tenantSlug, tenantId }),
    [expectedSessionId, tenantSlug, tenantId]
  );
  return <MediaLibrary key={JSON.stringify([expectedSessionId, tenantSlug, tenantId])} opts={opts} />;
}

function MediaLibrary({ opts }: { opts: GqlOpts }) {
  const t = useTranslations('data-table');
  const [page, setPage] = useState(1);
  const load = useCallback(async () => {
    if (!opts.expectedSessionId || !opts.tenantSlug || !opts.tenantId) {
      throw new Error('Sign in to view the media library.');
    }
    return Promise.all([listMedia(opts, { page, perPage: PAGE_SIZE }), mediaUsage(opts)]);
  }, [opts, page]);
  const { result, reload } = useAdminQuery(load, { retainResultOnReload: false });
  if (result.status === 'loading') return <p role='status'>Loading media…</p>;
  if (result.status === 'error') {
    return <p role='alert'>Media could not be loaded: {result.message}</p>;
  }
  const [{ items, total }, usage] = result.data;
  const pageCount = Math.max(1, Math.ceil(total / PAGE_SIZE));
  const handleChanged = () => {
    if (items.length === 1 && page > 1) setPage(page - 1);
    else reload();
  };

  return (
    <section>
      <h1>Media</h1>
      {usage ? (
        <p>
          {usage.fileCount} files, {formatBytes(usage.totalBytes)} total
        </p>
      ) : null}
      <DataTableStatic
        rows={items}
        getRowKey={(item) => item.id}
        ariaLabel='Media'
        emptyState='No media assets yet.'
        columns={[
          {
            id: 'file',
            header: 'File',
            cell: (item) =>
              isMediaPublicUrl(item.publicUrl) ? (
                <a href={item.publicUrl} target='_blank' rel='noreferrer'>
                  {item.originalName}
                </a>
              ) : (
                <span>{item.originalName}</span>
              )
          },
          { id: 'type', header: 'Type', cell: (item) => item.mimeType },
          {
            id: 'size',
            header: 'Size',
            cell: (item) => formatBytes(item.size)
          },
          {
            id: 'dimensions',
            header: 'Dimensions',
            cell: (item) =>
              item.width && item.height ? `${item.width}×${item.height}` : '—'
          },
          {
            id: 'owner',
            header: 'Owner module',
            cell: (item) => item.ownerModule
          },
          {
            id: 'uploaded',
            header: 'Uploaded',
            cell: (item) => item.createdAt
          },
          {
            id: 'actions',
            header: 'Actions',
            cell: (item) => (
              <MediaActions opts={opts} mediaId={item.id} onChanged={handleChanged} />
            )
          }
        ]}
      />
      <DataTablePaginationBar
        page={page}
        pageCount={pageCount}
        onPageChange={(next) => setPage(Math.max(1, Math.min(pageCount, next)))}
        previousLabel={t('previous-page')}
        nextLabel={t('next-page')}
      />
    </section>
  );
}
