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
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { loadMediaPage, type GqlOpts } from '../api/media';
import { mediaImageCandidates } from './media-image-candidates';

const PAGE_SIZE = 12;

interface MediaImagePickerProps {
  onPick: (id: string) => void;
  disabled?: boolean;
}

/** Lists Media under the authenticated dashboard scope and returns only a selected asset ID. */
export function MediaImagePicker({ onPick, disabled }: MediaImagePickerProps) {
  const t = useTranslations('media');
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  const [opened, setOpened] = useState(false);

  return (
    <div className='space-y-2'>
      <Button
        type='button'
        size='sm'
        variant='outline'
        aria-expanded={opened}
        disabled={disabled || loading || !graphqlScope?.tenantId}
        onClick={() => setOpened((value) => !value)}
      >
        {opened ? t('picker.close') : t('picker.open')}
      </Button>
      {opened && !loading && graphqlScope?.tenantId && (
        <MediaImagePickerPage
          key={JSON.stringify([scope?.key, graphqlScope.tenantId])}
          session={graphqlScope}
          tenantId={graphqlScope.tenantId}
          disabled={disabled}
          onPick={(id) => {
            if (disabled) return;
            onPick(id);
            setOpened(false);
          }}
        />
      )}
    </div>
  );
}

function MediaImagePickerPage({
  session,
  tenantId,
  onPick,
  disabled
}: MediaImagePickerProps & { session: GqlOpts; tenantId: string }) {
  const t = useTranslations('media');
  const [draftSearch, setDraftSearch] = useState('');
  const [query, setQuery] = useState({ page: 1, filenameSearch: '' });
  const { page, filenameSearch } = query;
  const load = useCallback(async () => {
    return loadMediaPage(session, {
      page,
      perPage: PAGE_SIZE,
      publicImagesOnly: true,
      filenameSearch
    });
  }, [session, page, filenameSearch]);
  const { result, reload } = useAdminQuery(load, {
    retainResultOnReload: false
  });
  const applySearch = () => {
    if (disabled) return;
    const term = draftSearch.trim();
    if (page !== 1 || term !== filenameSearch)
      setQuery({ page: 1, filenameSearch: term });
    else reload();
  };
  const search = (
    <div className='flex flex-wrap gap-2'>
      <Input
        type='search'
        maxLength={255}
        aria-label={t('picker.filename')}
        placeholder={t('picker.filename')}
        value={draftSearch}
        disabled={disabled}
        onChange={(event) => setDraftSearch(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
            event.preventDefault();
            event.stopPropagation();
            applySearch();
          }
        }}
        className='min-w-0 flex-1'
      />
      <Button
        type='button'
        variant='outline'
        size='sm'
        disabled={disabled}
        onClick={applySearch}
      >
        {t('picker.search')}
      </Button>
    </div>
  );
  if (result.status === 'loading')
    return (
      <div className='space-y-2'>
        {search}
        <p role='status'>{t('picker.loading')}</p>
      </div>
    );
  if (result.status === 'error') {
    return (
      <div className='space-y-2'>
        {search}
        <p role='alert'>{t('picker.unavailable')}</p>
        <Button
          type='button'
          variant='link'
          disabled={disabled}
          onClick={reload}
        >
          {t('picker.retry')}
        </Button>
      </div>
    );
  }

  const { page: displayedPage, library } = result.data;
  const images = mediaImageCandidates(library.items, tenantId);
  const changePage = (next: number) => {
    if (disabled) return;
    if (next === page) reload();
    else setQuery({ page: next, filenameSearch });
  };
  return (
    <div className='space-y-2 rounded-md border p-2'>
      {search}
      {images.length === 0 && <p role='status'>{t('picker.empty')}</p>}
      <ul className='grid max-h-56 grid-cols-2 gap-2 overflow-auto sm:grid-cols-3'>
        {images.map((image) => (
          <li key={image.id} className='min-w-0'>
            <button
              type='button'
              disabled={disabled}
              onClick={() => onPick(image.id)}
              className='hover:bg-accent w-full rounded-md border p-2 text-left text-xs'
            >
              {/* eslint-disable-next-line @next/next/no-img-element */}
              <img
                src={image.publicUrl}
                alt=''
                loading='lazy'
                referrerPolicy='no-referrer'
                className='h-14 w-full object-contain'
              />
              <span className='block break-words'>
                {image.originalName || image.filename}
              </span>
            </button>
          </li>
        ))}
      </ul>
      <div className='flex items-center gap-2'>
        <Button
          type='button'
          size='sm'
          variant='outline'
          disabled={disabled || displayedPage === 1}
          onClick={() => changePage(Math.max(1, displayedPage - 1))}
        >
          {t('picker.previous')}
        </Button>
        <span className='text-sm'>{displayedPage}</span>
        <Button
          type='button'
          size='sm'
          variant='outline'
          disabled={disabled || displayedPage * PAGE_SIZE >= library.total}
          onClick={() => changePage(displayedPage + 1)}
        >
          {t('picker.next')}
        </Button>
      </div>
    </div>
  );
}
