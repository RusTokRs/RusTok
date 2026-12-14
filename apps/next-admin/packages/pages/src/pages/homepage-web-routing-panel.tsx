'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import { Input, Label, NativeSelect } from '@rustok/ui-controls';
import { useCallback, useId, useState } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { Button } from '@/shared/ui/shadcn/button';
import {
  getHomepageWebRouting,
  setHomepageWebRouting,
  type HomepageScope,
  type HomepageWebRouting
} from '../api/homepages';
import type { GqlOpts } from '../api/pages';

interface Props extends HomepageScope {
  opts: GqlOpts;
  writePending: boolean;
  write: <T>(action: () => Promise<T>) => Promise<T>;
  onSaved: () => void;
}

export function HomepageWebRoutingPanel({ channelId, targetId, opts, ...props }: Props) {
  const t = useTranslations('pages.homepages.webRouting');
  const home = useTranslations('pages.homepages');
  const id = useId();
  const load = useCallback(() => getHomepageWebRouting({ channelId, targetId }, opts), [channelId, targetId, opts]);
  const { result, reload } = useAdminQuery(load, { retainResultOnReload: false });

  return (
    <section aria-labelledby={id} className='grid gap-4 rounded-md border p-4'>
      <h2 id={id} className='font-medium'>{t('title')}</h2>
      {result.status === 'loading' ? <p role='status'>{home('loading')}</p> : null}
      {result.status === 'error' ? (
        <div className='grid justify-items-start gap-3'>
          <p role='alert'>{home('loadError')}</p>
          <Button type='button' variant='outline' onClick={reload} disabled={props.writePending}>{home('reload')}</Button>
        </div>
      ) : null}
      {result.status === 'ready' ? <RoutingEditor initial={result.data} opts={opts} reload={reload} {...props} /> : null}
    </section>
  );
}

type EditorProps = Omit<Props, 'channelId' | 'targetId'> & { initial: HomepageWebRouting; reload: () => void };

function RoutingEditor({ initial, opts, reload, writePending, write, onSaved }: EditorProps) {
  const home = useTranslations('pages.homepages');
  const [routing, setRouting] = useState(initial);
  const [locale, setLocale] = useState('');
  const [saved, setSaved] = useState(false);
  const id = useId();
  const route = routing.routes.find((entry) => entry.locale === locale) ?? routing.routes[0];
  if (!route) return <p>{home('noSlots')}</p>;

  return (
    <>
      <div className='grid max-w-sm gap-2'>
        <Label htmlFor={id}>{home('language')}</Label>
        <NativeSelect id={id} value={route.locale} disabled={writePending} onChange={(event) => {
          setLocale(event.currentTarget.value);
          setSaved(false);
        }}>
          {routing.routes.map(({ locale }) => <option key={locale} value={locale}>{locale}</option>)}
        </NativeSelect>
      </div>
      <RoutingFields
        key={JSON.stringify([routing.revision, route.locale])}
        routing={routing}
        route={route}
        writePending={writePending}
        reload={reload}
        save={async (segment, hideLocalePrefix) => {
          setSaved(false);
          const updated = await write(() => setHomepageWebRouting({
            channelId: routing.channelId,
            targetId: routing.targetId,
            expectedRevision: routing.revision,
            locale: route.locale,
            segment,
            hideLocalePrefix
          }, opts));
          setRouting(updated);
          setSaved(true);
          onSaved();
        }}
      />
      {saved ? <p role='status'>{home('saved')}</p> : null}
    </>
  );
}

function RoutingFields({ routing, route, writePending, reload, save }: {
  routing: HomepageWebRouting;
  route: HomepageWebRouting['routes'][number];
  writePending: boolean;
  reload: () => void;
  save: (segment: string | null, hideLocalePrefix: boolean | null) => Promise<void>;
}) {
  const t = useTranslations('pages.homepages.webRouting');
  const home = useTranslations('pages.homepages');
  const id = useId();
  const [path, setPath] = useState(route.segment ?? '');
  const [prefix, setPrefix] = useState(routing.hideLocalePrefix === null ? 'inherit' : routing.hideLocalePrefix ? 'hide' : 'show');
  const [error, setError] = useState(false);
  const canEditShop = routing.canEditRouting && routing.canEditShopUrls;
  const segment = canEditShop ? path.trim().replace(/^\//, '').toLowerCase() || null : route.segment;
  const invalid = canEditShop && path.trim() !== '' && (
    !segment || segment.length > 63 || !/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(segment)
  );
  const hideLocalePrefix = prefix === 'inherit' ? null : prefix === 'hide';
  const changed = hideLocalePrefix !== routing.hideLocalePrefix || segment !== route.segment;
  const cannotSave = !routing.canEditRouting || writePending || error || invalid || !changed;
  const stateLabel = (hide: boolean) => t(hide ? 'hide' : 'show');
  const effectiveHide = routing.hideLocalePrefix ?? routing.inheritedHideLocalePrefix;
  const effectiveSegment = route.segment ?? route.inheritedSegment;

  return (
    <form className='grid gap-4' onSubmit={async (event) => {
      event.preventDefault();
      if (cannotSave) return;
      try {
        await save(segment, hideLocalePrefix);
      } catch {
        setError(true);
      }
    }}>
      {!routing.canEditRouting ? <p className='text-muted-foreground text-sm'>{t('readOnly')}</p> : null}
      <div className='grid gap-2'>
        <Label htmlFor={id + '-prefix'}>{t('prefix')}</Label>
        <NativeSelect
          id={id + '-prefix'}
          value={prefix}
          disabled={writePending || !routing.canEditRouting}
          aria-describedby={id + '-prefix-help'}
          onChange={(event) => setPrefix(event.currentTarget.value)}
        >
          <option value='inherit'>{t('inherit')}</option>
          <option value='show'>{t('show')}</option>
          <option value='hide'>{t('hide')}</option>
        </NativeSelect>
        <p id={id + '-prefix-help'} className='text-muted-foreground text-sm'>
          {t('prefixHelp')} {t('effective')} {stateLabel(effectiveHide)}. {t('inherited')} {stateLabel(routing.inheritedHideLocalePrefix)}.
        </p>
      </div>
      <div className='grid gap-2'>
          <Label htmlFor={id + '-shop'}>{t('shopSegment')}</Label>
          <Input
            id={id + '-shop'}
            dir='ltr'
            value={path}
            autoComplete='off'
            autoCapitalize='none'
            spellCheck={false}
            placeholder={'/' + route.inheritedSegment}
            aria-invalid={invalid}
            aria-describedby={id + '-shop-help'}
            disabled={writePending || !canEditShop}
            onChange={(event) => setPath(event.currentTarget.value)}
          />
          <p id={id + '-shop-help'} className='text-muted-foreground text-sm'>
            {invalid ? t('invalidSegment') : t('shopHelp')}
          </p>
          <p className='text-muted-foreground text-sm'>
            {t('effective')} <code dir='ltr'>/{effectiveSegment}</code>.{' '}
            {t('inherited')} <code dir='ltr'>/{route.inheritedSegment}</code>.{' '}
            {t('shopCompatibility')}
          </p>
        {!routing.canEditShopUrls && routing.canEditRouting ? (
          <p className='text-muted-foreground text-sm'>{t('shopUnavailable')}</p>
        ) : null}
      </div>
      <div className='flex flex-wrap gap-2'>
        {routing.canEditRouting ? <Button type='submit' disabled={cannotSave}>{t('save')}</Button> : null}
        <Button type='button' variant='outline' disabled={writePending} onClick={reload}>{home('reload')}</Button>
      </div>
      {error ? <p role='alert'>{home('saveError')}</p> : null}
    </form>
  );
}
