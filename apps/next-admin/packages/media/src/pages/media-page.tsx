'use client';

import { useCallback, useRef, useState } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { Button } from '@/shared/ui/shadcn/button';
import { DataTablePaginationBar, DataTableStatic } from '@/widgets/data-table';
import type { GqlOpts } from '../api/media';
import {
  deleteMedia,
  formatBytes,
  loadMediaPage,
  mediaUsage
} from '../api/media';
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
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  if (loading) return <p role='status'>Loading media…</p>;
  if (
    !scope ||
    !graphqlScope ||
    expectedSessionId !== scope.sessionId ||
    tenantSlug !== scope.tenantSlug ||
    tenantId !== scope.tenantId
  ) {
    return <p role='alert'>Sign in to view the media library.</p>;
  }
  return <MediaLibrary key={scope.key} opts={graphqlScope} />;
}

function MediaLibrary({ opts }: { opts: GqlOpts }) {
  const t = useTranslations('data-table');
  const mediaT = useTranslations('media');
  const [page, setPage] = useState(1);
  const [deleting, setDeleting] = useState<string | null>(null);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  // The ref closes the interval before React commits disabled buttons.
  const deleteGate = useRef(false);
  const load = useCallback(async () => {
    if (!opts.expectedSessionId || !opts.tenantSlug || !opts.tenantId) {
      throw new Error('Sign in to view the media library.');
    }
    return Promise.all([
      loadMediaPage(opts, { page, perPage: PAGE_SIZE }),
      mediaUsage(opts)
    ]);
  }, [opts, page]);
  const { result, reload } = useAdminQuery(load, {
    retainResultOnReload: false
  });
  if (result.status === 'loading') return <p role='status'>Loading media…</p>;
  if (result.status === 'error') {
    return (
      <div>
        <p role='alert'>Media could not be loaded: {result.message}</p>
        {deleteError && <p role='alert'>{deleteError}</p>}
        <Button type='button' variant='outline' onClick={reload}>
          {mediaT('picker.retry')}
        </Button>
      </div>
    );
  }
  const [
    {
      page: displayedPage,
      library: { items, total }
    },
    usage
  ] = result.data;
  const pageCount = Math.max(1, Math.ceil(total / PAGE_SIZE));
  const handleDelete = async (mediaId: string) => {
    if (deleteGate.current) return;
    deleteGate.current = true;
    setDeleting(mediaId);
    setDeleteError(null);
    try {
      if (!(await deleteMedia(mediaId, opts))) {
        throw new Error('Media deletion was not confirmed');
      }
    } catch (cause) {
      setDeleteError(cause instanceof Error ? cause.message : 'Delete failed');
    } finally {
      // A failed response may still follow a committed deletion. Refresh
      // owner truth rather than guessing from the previous page length.
      reload();
      deleteGate.current = false;
      setDeleting(null);
    }
  };

  return (
    <section>
      <h1>Media</h1>
      {deleteError && <p role='alert'>{deleteError}</p>}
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
              item.width != null &&
              item.height != null &&
              item.width > 0 &&
              item.height > 0
                ? `${item.width}×${item.height}`
                : '—'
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
              <MediaActions
                disabled={deleting !== null}
                pending={deleting === item.id}
                onDelete={() => void handleDelete(item.id)}
              />
            )
          }
        ]}
      />
      <DataTablePaginationBar
        page={displayedPage}
        pageCount={pageCount}
        disabled={deleting !== null}
        onPageChange={(next) => {
          if (deleteGate.current) return;
          const requested = Math.max(1, Math.min(pageCount, next));
          if (requested === page) reload();
          else setPage(requested);
        }}
        previousLabel={t('previous-page')}
        nextLabel={t('next-page')}
      />
    </section>
  );
}
