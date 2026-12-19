/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

'use client';

import { useCallback, useState } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { getMediaItem, type GqlOpts } from '../api/media';
import { mediaImageCandidates } from './media-image-candidates';

export function SelectedMediaImage({ id }: { id: string }) {
  const { scope, graphqlScope } = useDashboardSessionScope();
  if (!scope || !graphqlScope) return null;
  return (
    <Preview
      key={JSON.stringify([scope.key, id])}
      id={id}
      opts={graphqlScope}
    />
  );
}

function Preview({ id, opts }: { id: string; opts: GqlOpts }) {
  const t = useTranslations('media');
  const [broken, setBroken] = useState(false);
  const load = useCallback(async () => {
    const item = await getMediaItem(opts, id);
    if (
      !item ||
      !opts.tenantId ||
      !mediaImageCandidates([item], opts.tenantId).length
    )
      return null;
    return item;
  }, [opts, id]);
  const { result } = useAdminQuery(load, { retainResultOnReload: false });
  if (result.status === 'loading')
    return (
      <p role='status' className='text-sm'>
        {t('preview.loading')}
      </p>
    );
  if (result.status !== 'ready' || !result.data) {
    return (
      <p role='status' className='text-muted-foreground text-sm'>
        {t('preview.unavailable')}
      </p>
    );
  }
  const { publicUrl, originalName, filename } = result.data;
  const name = originalName.trim() || filename.trim();
  return (
    <div className='flex min-w-0 items-center gap-3 rounded-md border p-2'>
      {broken ? (
        <p role='status' className='text-muted-foreground text-sm'>
          {t('preview.unavailable')}
        </p>
      ) : (
        // Media delivery can use tenant-specific CDN addresses.
        // eslint-disable-next-line @next/next/no-img-element
        <img
          src={publicUrl}
          alt={name ? '' : t('preview.image')}
          width={64}
          height={64}
          referrerPolicy='no-referrer'
          className='size-16 shrink-0 rounded object-contain'
          onError={() => setBroken(true)}
        />
      )}
      {name && <span className='min-w-0 text-sm break-words'>{name}</span>}
    </div>
  );
}
