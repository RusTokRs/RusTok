'use client';

import { useCallback, useMemo } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import type { GqlOpts } from '../api/media';
import { formatBytes, listMedia, mediaUsage } from '../api/media';
import { MediaActions } from '../components/media-actions';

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
  const load = useCallback(async () => {
    if (!opts.expectedSessionId || !opts.tenantSlug || !opts.tenantId) {
      throw new Error('Sign in to view the media library.');
    }
    return Promise.all([listMedia(opts), mediaUsage(opts)]);
  }, [opts]);
  const { result, reload } = useAdminQuery(load);
  if (result.status === 'loading') return <p role='status'>Loading media…</p>;
  if (result.status === 'error') {
    return <p role='alert'>Media could not be loaded: {result.message}</p>;
  }
  const [{ items }, usage] = result.data;

  return (
    <section>
      <h1>Media</h1>
      {usage ? (
        <p>
          {usage.fileCount} files, {formatBytes(usage.totalBytes)} total
        </p>
      ) : null}
      {items.length === 0 ? (
        <p>No media assets yet.</p>
      ) : (
        <table>
          <thead>
            <tr>
              <th>File</th>
              <th>Type</th>
              <th>Size</th>
              <th>Dimensions</th>
              <th>Owner module</th>
              <th>Uploaded</th>
              <th>Actions</th>
            </tr>
          </thead>
          <tbody>
            {items.map((item) => (
              <tr key={item.id}>
                <td>
                  <a href={item.publicUrl} target='_blank' rel='noreferrer'>
                    {item.originalName}
                  </a>
                </td>
                <td>{item.mimeType}</td>
                <td>{formatBytes(item.size)}</td>
                <td>
                  {item.width && item.height
                    ? `${item.width}×${item.height}`
                    : '—'}
                </td>
                <td>{item.ownerModule}</td>
                <td>{item.createdAt}</td>
                <td>
                  <MediaActions opts={opts} mediaId={item.id} onChanged={reload} />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}
