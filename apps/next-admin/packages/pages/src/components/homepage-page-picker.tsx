'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import { Input, Label, NativeSelect } from '@rustok/ui-controls';
import { useCallback, useEffect, useId, useMemo, useState } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { Button } from '@/shared/ui/shadcn/button';
import {
  getHomepagePageOptions,
  type HomepagePageOption
} from '../api/homepages';
import type { GqlOpts } from '../api/pages';

interface Scope {
  opts: GqlOpts;
  channelId: string;
  locale: string;
}

function displayLabel(page: HomepagePageOption | undefined): string | null {
  const title = page?.title?.trim();
  const slug = page?.slug?.trim();
  return title && slug && title !== slug
    ? `${title} (/${slug})`
    : title || (slug ? `/${slug}` : null);
}

function useAssignmentNames(
  { opts, channelId, locale }: Scope,
  pageId: string | null,
  inheritedPageId: string | null
) {
  const ids = useMemo(
    () => [
      ...new Set(
        [pageId, inheritedPageId].filter((id): id is string => id !== null)
      )
    ],
    [pageId, inheritedPageId]
  );
  const load = useCallback(async () => {
    if (!ids.length) return [];
    const { included } = await getHomepagePageOptions(
      { channelId, locale, includePageIds: ids },
      opts
    );
    return included.filter((page) => ids.includes(page.id));
  }, [opts, channelId, locale, ids]);
  return useAdminQuery(load, { retainResultOnReload: false });
}

export function HomepageAssignmentNames({
  scope,
  pageId,
  inheritedPageId,
  readOnly,
  target
}: {
  scope: Scope;
  pageId: string | null;
  inheritedPageId: string | null;
  readOnly: boolean;
  target: boolean;
}) {
  const t = useTranslations('pages.homepages');
  const { result, reload } = useAssignmentNames(scope, pageId, inheritedPageId);
  function name(id: string | null) {
    if (!id) return t('notAssigned');
    if (result.status === 'loading') return t('picker.loading');
    if (result.status === 'error') return t('picker.nameError');
    const page = result.data.find((page) => page.id === id);
    return page ? (
      <span className='break-words'>
        {displayLabel(page) ?? t('picker.untitled')}
      </span>
    ) : (
      <span>
        {t('picker.unavailable')} <code className='break-all'>{id}</code>
      </span>
    );
  }

  return (
    <div className='text-muted-foreground grid gap-1 text-sm'>
      {readOnly ? <p>{t('unsupported')}</p> : null}
      {target ? (
        <>
          <p>{pageId ? t('overridden') : t('inheriting')}</p>
          <p>
            {t('channelPage')} {name(inheritedPageId)}
          </p>
        </>
      ) : null}
      {pageId ? (
        <p>
          {t('picker.current')} {name(pageId)}
        </p>
      ) : null}
      {result.status === 'error' && (pageId || inheritedPageId) ? (
        <Button
          type='button'
          variant='ghost'
          className='w-fit'
          onClick={reload}
        >
          {t('picker.retryNames')}
        </Button>
      ) : null}
    </div>
  );
}

export function HomepagePagePicker({
  scope: { opts, channelId, locale },
  initialId,
  selectedId,
  onChange,
  target,
  disabled
}: {
  scope: Scope;
  initialId: string | null;
  selectedId: string | null;
  onChange: (id: string | null) => void;
  target: boolean;
  disabled: boolean;
}) {
  const t = useTranslations('pages.homepages.picker');
  const id = useId();
  const [input, setInput] = useState('');
  const [view, setView] = useState({ search: '', offsets: [0] });
  const [selection, setSelection] = useState<HomepagePageOption | null>(null);
  const draft = input.trim();
  const offset = view.offsets[view.offsets.length - 1];
  const { result, reload } = useAdminQuery(
    useCallback(
      () =>
        getHomepagePageOptions(
          {
            channelId,
            locale,
            search: view.search || undefined,
            offset,
            includePageIds: initialId ? [initialId] : undefined
          },
          opts
        ),
      [opts, channelId, locale, view.search, offset, initialId]
    ),
    { retainResultOnReload: false }
  );
  useEffect(() => {
    if (draft === view.search) return;
    const timer = setTimeout(
      () => setView({ search: draft, offsets: [0] }),
      250
    );
    return () => clearTimeout(timer);
  }, [draft, view.search]);

  const ready =
    draft === view.search && result.status === 'ready' ? result.data : null;
  const error = draft === view.search && result.status === 'error';
  const loading = draft !== view.search || result.status === 'loading';
  const choices = new Map<string, HomepagePageOption>();
  for (const page of ready?.options ?? []) choices.set(page.id, page);
  for (const page of ready?.included ?? [])
    if (page.id === initialId) choices.set(page.id, page);
  if (selection && selection.id === selectedId)
    choices.set(selection.id, selection);
  const missingCurrent = !!selectedId && !choices.has(selectedId);

  return (
    <div className='grid gap-2'>
      <Label htmlFor={id + '-search'}>{t('search')}</Label>
      <Input
        id={id + '-search'}
        type='search'
        value={input}
        onChange={(event) => setInput(event.currentTarget.value)}
        onKeyDown={(event) => {
          if (event.key !== 'Enter' || event.nativeEvent.isComposing) return;
          event.preventDefault();
          if (draft !== view.search) setView({ search: draft, offsets: [0] });
        }}
        maxLength={128}
        autoComplete='off'
        disabled={disabled}
      />
      <Label htmlFor={id}>{t('label')}</Label>
      <NativeSelect
        id={id}
        value={selectedId ?? ''}
        disabled={disabled}
        aria-describedby={id + '-help'}
        onChange={(event) => {
          const value = event.currentTarget.value;
          if (!value) {
            setSelection(null);
            onChange(null);
            return;
          }
          const chosen = choices.get(value);
          if (!chosen) return;
          setSelection(chosen);
          onChange(chosen.id);
        }}
      >
        <option value=''>{target ? t('inherit') : t('unassign')}</option>
        {missingCurrent ? (
          <option disabled value={selectedId ?? ''}>
            {t('currentSelection')}
          </option>
        ) : null}
        {Array.from(choices.values(), (page) => (
          <option key={page.id} value={page.id}>
            {displayLabel(page) ?? t('untitled')}
          </option>
        ))}
      </NativeSelect>
      <p id={id + '-help'} className='text-muted-foreground text-sm'>
        {t(target ? 'inheritHelp' : 'unassignHelp')}
      </p>
      {loading ? (
        <p role='status' className='text-muted-foreground text-sm'>
          {t('loading')}
        </p>
      ) : null}
      {error ? <p role='alert'>{t('searchError')}</p> : null}
      {ready?.options.length === 0 ? (
        <p role='status' className='text-muted-foreground text-sm'>
          {t('empty')}
        </p>
      ) : null}
      {view.offsets.length > 1 || ready?.nextOffset != null || error ? (
        <div className='flex flex-wrap gap-2'>
          {view.offsets.length > 1 ? (
            <Button
              type='button'
              size='sm'
              variant='outline'
              disabled={disabled || loading}
              onClick={() =>
                setView((state) => ({
                  ...state,
                  offsets: state.offsets.slice(0, -1)
                }))
              }
            >
              {t('previous')}
            </Button>
          ) : null}
          {ready?.nextOffset != null ? (
            <Button
              type='button'
              size='sm'
              variant='outline'
              disabled={disabled}
              onClick={() => {
                const next = ready.nextOffset;
                if (next === null) return;
                setView((state) =>
                  state.offsets.at(-1) === offset
                    ? { ...state, offsets: [...state.offsets, next] }
                    : state
                );
              }}
            >
              {t('next')}
            </Button>
          ) : null}
          {error ? (
            <Button
              type='button'
              size='sm'
              variant='outline'
              onClick={reload}
              disabled={disabled}
            >
              {t('retry')}
            </Button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
