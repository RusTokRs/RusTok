'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import { Label, NativeSelect } from '@rustok/ui-controls';
import { useRouter } from 'next/navigation';
import { useCallback, useId, useRef, useState } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { GraphqlError } from '@/lib/graphql';
import { Button } from '@/shared/ui/shadcn/button';
import {
  getHomepageChannels,
  getHomepageWorkspace,
  setHomepageAssignment,
  type HomepageScope,
  type HomepageWorkspace
} from '../api/homepages';
import type { GqlOpts } from '../api/pages';
import {
  HomepageAssignmentNames,
  HomepagePagePicker
} from '../components/homepage-page-picker';
import { HomepageWebRoutingPanel } from './homepage-web-routing-panel';

const PATH = '/dashboard/pages/homepages';

interface Props {
  opts: GqlOpts;
  channelId?: string;
  targetId?: string;
  invalidScope: boolean;
}

export default function PagesHomepagesPage({
  opts,
  channelId,
  targetId,
  invalidScope
}: Props) {
  const t = useTranslations('pages.homepages');
  const router = useRouter();
  const id = useId();
  const load = useCallback(() => getHomepageChannels(opts), [opts]);
  const { result, reload } = useAdminQuery(load, {
    retainResultOnReload: false
  });

  function changeScope(channel: string, target?: string) {
    const params = new URLSearchParams();
    if (channel) params.set('channel_id', channel);
    if (channel && target) params.set('target_id', target);
    router.replace(params.size ? `${PATH}?${params}` : PATH);
  }

  if (result.status === 'loading') return <p role='status'>{t('loading')}</p>;
  if (result.status === 'error') {
    return (
      <div className='grid justify-items-start gap-3'>
        <p role='alert'>{t('loadError')}</p>
        <Button type='button' variant='outline' onClick={reload}>
          {t('reload')}
        </Button>
      </div>
    );
  }

  const channels = result.data;
  if (!channels.length) return <p>{t('noChannels')}</p>;
  const channel = invalidScope
    ? undefined
    : channelId === undefined && channels.length === 1
      ? channels[0]
      : channels.find((entry) => entry.id === channelId);
  const target = channel?.targets.find((entry) => entry.id === targetId);
  const unavailable =
    invalidScope ||
    (channelId !== undefined && !channel) ||
    (targetId !== undefined && !target);

  return (
    <div className='grid gap-4'>
      <div className='grid gap-3 sm:grid-cols-2'>
        {channels.length !== 1 || !channel ? (
          <div className='grid gap-2'>
            <Label htmlFor={id + '-channel'}>{t('channel')}</Label>
            <NativeSelect
              id={id + '-channel'}
              value={channel?.id ?? ''}
              onChange={(e) => changeScope(e.target.value)}
            >
              <option value=''>{t('chooseChannel')}</option>
              {channels.map((entry) => (
                <option key={entry.id} value={entry.id}>
                  {entry.name} ({entry.slug})
                </option>
              ))}
            </NativeSelect>
          </div>
        ) : null}
        {channel ? (
          <div className='grid gap-2'>
            <Label htmlFor={id + '-target'}>{t('target')}</Label>
            <NativeSelect
              id={id + '-target'}
              value={
                target?.id ?? (targetId === undefined ? '' : 'unavailable')
              }
              onChange={(e) => changeScope(channel.id, e.target.value)}
            >
              {targetId !== undefined && !target ? (
                <option value='unavailable' disabled>
                  {t('unavailable')}
                </option>
              ) : null}
              <option value=''>{t('channelDefault')}</option>
              {channel.targets.map((entry) => (
                <option key={entry.id} value={entry.id}>
                  {entry.label} ({entry.targetType})
                </option>
              ))}
            </NativeSelect>
          </div>
        ) : null}
      </div>
      {unavailable ? <p role='alert'>{t('unavailable')}</p> : null}
      {!unavailable && channel ? (
        <>
          <p className='text-muted-foreground text-sm'>
            {target
              ? t(target.isWeb ? 'webHint' : 'nonWebHint')
              : t('defaultHint')}
          </p>
          <HomepageScopeEditors
            key={JSON.stringify([channel.id, target?.id ?? null])}
            opts={opts}
            channelId={channel.id}
            targetId={target?.id ?? null}
            readOnly={target?.supportsPages === false}
            hasWebRouting={
              target
                ? target.isWeb
                : channel.targets.some((entry) => entry.isWeb)
            }
          />
        </>
      ) : null}
    </div>
  );
}

function HomepageScopeEditors({
  opts,
  channelId,
  targetId,
  readOnly,
  hasWebRouting
}: HomepageScope & {
  opts: GqlOpts;
  readOnly: boolean;
  hasWebRouting: boolean;
}) {
  const [assignmentObservation, refreshAssignments] = useState(0);
  const [routingObservation, refreshRouting] = useState(0);
  const writeLock = useRef(false);
  const [writePending, setWritePending] = useState(false);

  async function write<T>(action: () => Promise<T>) {
    if (writeLock.current)
      throw new Error('A homepage change is already pending.');
    writeLock.current = true;
    setWritePending(true);
    try {
      return await action();
    } finally {
      writeLock.current = false;
      setWritePending(false);
    }
  }

  return (
    <>
      <Workspace
        key={assignmentObservation}
        opts={opts}
        channelId={channelId}
        targetId={targetId}
        readOnly={readOnly}
        writePending={writePending}
        write={write}
        onSaved={() => refreshRouting((value) => value + 1)}
      />
      {hasWebRouting ? (
        <HomepageWebRoutingPanel
          key={routingObservation}
          opts={opts}
          channelId={channelId}
          targetId={targetId}
          writePending={writePending}
          write={write}
          onSaved={() => refreshAssignments((value) => value + 1)}
        />
      ) : null}
    </>
  );
}

interface SharedWrite {
  writePending: boolean;
  write: <T>(action: () => Promise<T>) => Promise<T>;
  onSaved: () => void;
}

function Workspace({
  opts,
  channelId,
  targetId,
  readOnly,
  ...shared
}: HomepageScope & { opts: GqlOpts; readOnly: boolean } & SharedWrite) {
  const t = useTranslations('pages.homepages');
  const load = useCallback(
    () => getHomepageWorkspace({ channelId, targetId }, opts),
    [channelId, targetId, opts]
  );
  const { result, reload } = useAdminQuery(load, {
    retainResultOnReload: false
  });
  if (result.status === 'loading') return <p role='status'>{t('loading')}</p>;
  if (result.status === 'error') {
    return (
      <div className='grid justify-items-start gap-3'>
        <p role='alert'>{t('loadError')}</p>
        <Button type='button' variant='outline' onClick={reload}>
          {t('reload')}
        </Button>
      </div>
    );
  }
  return (
    <WorkspaceEditor
      snapshot={result.data}
      opts={opts}
      reload={reload}
      readOnly={readOnly}
      {...shared}
    />
  );
}

function WorkspaceEditor({
  snapshot,
  opts,
  reload,
  readOnly,
  writePending,
  write,
  onSaved
}: {
  snapshot: HomepageWorkspace;
  opts: GqlOpts;
  reload: () => void;
  readOnly: boolean;
} & SharedWrite) {
  const t = useTranslations('pages.homepages');
  const [workspace, setWorkspace] = useState(snapshot);
  const [locale, setLocale] = useState('');
  const [section, setSection] = useState('');
  const [saved, setSaved] = useState(false);
  const [saving, setSaving] = useState(false);
  const id = useId();
  const sections = workspace.sections;
  if (!workspace.locales.length || !sections.length)
    return <p>{t('noSlots')}</p>;
  const activeLocale = workspace.locales.includes(locale)
    ? locale
    : workspace.locales[0];
  const activeSection = sections.some((entry) => entry.key === section)
    ? section
    : sections[0].key;
  const assignment = workspace.assignments.find(
    (item) => item.locale === activeLocale && item.section === activeSection
  );
  const scope = { opts, channelId: workspace.channelId, locale: activeLocale };
  const label = (key: string) => {
    switch (key) {
      case 'site':
        return t('site');
      case 'shop':
        return t('shop');
      case 'blog':
        return t('blog');
      case 'forum':
        return t('forum');
      case 'forum_category':
        return t('forumCategory');
      case 'forum_topic':
        return t('forumTopic');
      case 'category':
        return t('category');
      default:
        return key;
    }
  };

  return (
    <section aria-labelledby={id} className='grid gap-4 rounded-md border p-4'>
      <h2 id={id} className='font-medium'>
        {t('assignment')}
      </h2>
      <div className='grid gap-3 sm:grid-cols-2'>
        <div className='grid gap-2'>
          <Label htmlFor={id + '-locale'}>{t('language')}</Label>
          <NativeSelect
            id={id + '-locale'}
            value={activeLocale}
            disabled={saving || writePending}
            onChange={(e) => {
              setSaved(false);
              setLocale(e.target.value);
            }}
          >
            {workspace.locales.map((value) => (
              <option key={value} value={value}>
                {value}
              </option>
            ))}
          </NativeSelect>
        </div>
        <div className='grid gap-2'>
          <Label htmlFor={id + '-section'}>{t('section')}</Label>
          <NativeSelect
            id={id + '-section'}
            value={activeSection}
            disabled={saving || writePending}
            onChange={(e) => {
              setSaved(false);
              setSection(e.target.value);
            }}
          >
            {sections.map(({ key }) => (
              <option key={key} value={key}>
                {label(key)}
              </option>
            ))}
          </NativeSelect>
        </div>
      </div>
      {readOnly ? (
        <HomepageAssignmentNames
          key={JSON.stringify([
            workspace.revision,
            activeLocale,
            activeSection
          ])}
          scope={scope}
          pageId={assignment?.pageId ?? null}
          inheritedPageId={assignment?.inheritedPageId ?? null}
          target={workspace.targetId !== null}
          readOnly
        />
      ) : (
        <AssignmentEditor
          key={JSON.stringify([
            workspace.revision,
            activeLocale,
            activeSection
          ])}
          scope={scope}
          explicitPageId={assignment?.pageId ?? null}
          inheritedPageId={assignment?.inheritedPageId ?? null}
          target={workspace.targetId !== null}
          reload={reload}
          writePending={writePending}
          onSave={async (pageId) => {
            setSaved(false);
            setSaving(true);
            try {
              const updated = await write(() =>
                setHomepageAssignment(
                  {
                    channelId: workspace.channelId,
                    targetId: workspace.targetId,
                    expectedRevision: workspace.revision,
                    locale: activeLocale,
                    section: activeSection,
                    pageId
                  },
                  opts
                )
              );
              setWorkspace(updated);
              onSaved();
              setSaved(true);
            } finally {
              setSaving(false);
            }
          }}
        />
      )}
      {saved ? <p role='status'>{t('saved')}</p> : null}
    </section>
  );
}

function AssignmentEditor({
  scope,
  explicitPageId,
  inheritedPageId,
  target,
  onSave,
  reload,
  writePending
}: {
  scope: { opts: GqlOpts; channelId: string; locale: string };
  explicitPageId: string | null;
  inheritedPageId: string | null;
  target: boolean;
  onSave: (pageId: string | null) => Promise<void>;
  writePending: boolean;
  reload: () => void;
}) {
  const t = useTranslations('pages.homepages');
  const [pageId, setPageId] = useState(explicitPageId);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<
    { kind: 'layout'; detail: string } | { kind: 'unknown' } | null
  >(null);
  const locked = useRef(false);

  return (
    <form
      className='grid gap-3'
      onSubmit={async (event) => {
        event.preventDefault();
        if (
          locked.current ||
          writePending ||
          error ||
          pageId === explicitPageId
        )
          return;
        locked.current = true;
        setPending(true);
        setError(null);
        try {
          await onSave(pageId);
        } catch (cause) {
          if (
            cause instanceof GraphqlError &&
            cause.code === 'PAGES_FORUM_LAYOUT_INVALID' &&
            cause.outcome === 'rejected'
          ) {
            setError({ kind: 'layout', detail: cause.message });
          } else {
            setError({ kind: 'unknown' });
          }
        } finally {
          locked.current = false;
          setPending(false);
        }
      }}
    >
      <HomepageAssignmentNames
        scope={scope}
        pageId={explicitPageId}
        inheritedPageId={inheritedPageId}
        target={target}
        readOnly={false}
      />
      <HomepagePagePicker
        scope={scope}
        initialId={explicitPageId}
        selectedId={pageId}
        onChange={(value) => {
          setPageId(value);
          if (error?.kind === 'layout') setError(null);
        }}
        target={target}
        disabled={pending || writePending}
      />
      <div className='flex flex-wrap gap-2'>
        <Button
          type='submit'
          disabled={
            pending ||
            writePending ||
            Boolean(error) ||
            pageId === explicitPageId
          }
        >
          {t('save')}
        </Button>
        <Button
          type='button'
          variant='outline'
          disabled={pending || writePending}
          onClick={reload}
        >
          {t('reload')}
        </Button>
      </div>
      {error?.kind === 'layout' ? (
        <div role='alert' className='space-y-1'>
          <p>{t('forumLayoutInvalid')}</p>
          <p className='text-sm'>{error.detail}</p>
        </div>
      ) : error ? <p role='alert'>{t('saveError')}</p> : null}
    </form>
  );
}
