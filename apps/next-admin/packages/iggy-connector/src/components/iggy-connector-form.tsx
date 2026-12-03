'use client';

import type { GqlOpts } from '../api/iggy-connector';
import { useTranslations } from '@rustok/next-fluent/client';
import { useEffect, useState, useTransition } from 'react';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import {
  type IggyConnectorConfiguration,
  type IggyConnectorInput,
  saveIggyConnectorConfiguration
} from '../api/iggy-connector';

interface IggyConnectorFormProps {
  configuration: IggyConnectorConfiguration;
  opts: GqlOpts;
  onSaved: () => void;
  onReadinessChange?: (ready: boolean) => void;
}

import {
  bundledInput,
  bundledState,
  canEnableBundled,
  CONNECTOR_MODES,
  isReadyForProfile,
  parseAddresses,
  readinessKey,
  saveOutcomeKey
} from './iggy-connector-model';

export function IggyConnectorForm({
  configuration,
  opts,
  onSaved,
  onReadinessChange
}: IggyConnectorFormProps) {
  const t = useTranslations('iggy');
  const [isPending, startTransition] = useTransition();
  const [mode, setMode] = useState(configuration.desiredMode);
  const [addresses, setAddresses] = useState(
    configuration.externalAddresses.join('\n')
  );
  const [username, setUsername] = useState(configuration.externalUsername);
  const [resolver, setResolver] = useState(
    configuration.passwordResolver === 'deployment'
      ? 'env'
      : configuration.passwordResolver || 'env'
  );
  const [passwordKey, setPasswordKey] = useState(
    configuration.passwordResolver === 'deployment'
      ? ''
      : configuration.passwordKey
  );
  const [tlsEnabled, setTlsEnabled] = useState(configuration.tlsEnabled);
  const [tlsDomain, setTlsDomain] = useState(configuration.tlsDomain ?? '');
  const [result, setResult] = useState<{ ok: boolean; message: string } | null>(
    null
  );

  const [hasExternalEdits, setHasExternalEdits] = useState(false);
  const local = bundledState(configuration);
  const ready = !isPending && isReadyForProfile(configuration, mode, hasExternalEdits);

  useEffect(() => {
    onReadinessChange?.(ready);
  }, [onReadinessChange, ready]);

  useEffect(() => {
    return () => onReadinessChange?.(false);
  }, [onReadinessChange]);

  function save(input: IggyConnectorInput) {
    if (isPending) return;
    startTransition(async () => {
      try {
        const outcome = await saveIggyConnectorConfiguration(input, opts);
        setResult({
          ok: true,
          message: t(
            saveOutcomeKey(configuration.activeMode, outcome.restartRequired)
          )
        });
        if (input.mode === 'external') setHasExternalEdits(false);
        onSaved();
      } catch (error) {
        setResult({ ok: false, message: String(error) });
      }
    });
  }

  function saveExternal() {
    save({
      mode: 'external',
      externalAddresses: parseAddresses(addresses),
      externalUsername: username,
      passwordResolver: resolver,
      passwordKey,
      tlsEnabled,
      tlsDomain: tlsDomain.trim() || null
    });
  }

  return (
    <div className='space-y-6'>
      <Card>
        <CardHeader>
          <CardTitle>{t('connection.mode')}</CardTitle>
        </CardHeader>
        <CardContent className='space-y-5'>
          <div className='grid gap-3 md:grid-cols-2'>
            {CONNECTOR_MODES.map((value) => (
              <Button
                key={value}
                type='button'
                variant={mode === value ? 'default' : 'outline'}
                aria-pressed={mode === value}
                disabled={isPending}
                onClick={() => {
                  setMode(value);
                  setResult(null);
                }}
              >
                {t(`mode.${value}`)}
              </Button>
            ))}
          </div>

          <dl className='grid max-w-xl grid-cols-2 gap-2 text-sm'>
            <dt className='text-muted-foreground'>{t('active.mode')}</dt>
            <dd className='font-mono'>{configuration.activeMode}</dd>
            <dt className='text-muted-foreground'>{t('desired.mode')}</dt>
            <dd className='font-mono'>{configuration.desiredMode}</dd>
            <dt className='text-muted-foreground'>{t('status')}</dt>
            <dd>{t(readinessKey(configuration))}</dd>
          </dl>

          {configuration.configurationError && (
            <p className='rounded-lg border border-amber-500/30 bg-amber-500/10 p-3 text-sm text-amber-800 dark:text-amber-300'>
              {configuration.configurationError}
            </p>
          )}
        </CardContent>
      </Card>

      {mode === 'bundled' && (
        <Card>
          <CardHeader>
            <CardTitle>{t('mode.bundled')}</CardTitle>
          </CardHeader>
          <CardContent className='space-y-3'>
            <p role='status'>{t(`bundled.${local}`)}</p>
            {local === 'missing' && (
              <details>
                <summary>{t('install')}</summary>
                <p>{t('install.help')}</p>
              </details>
            )}
            {canEnableBundled(configuration, local) && (
              <Button onClick={() => save(bundledInput())} disabled={isPending}>
                {t(isPending ? 'saving' : 'enable')}
              </Button>
            )}
          </CardContent>
        </Card>
      )}

      {mode === 'external' && (
        <Card>
          <CardHeader>
            <CardTitle>{t('mode.external')}</CardTitle>
          </CardHeader>
          <CardContent className='space-y-4'>
            <fieldset
              className='grid gap-5 md:grid-cols-2'
              disabled={isPending}
              onChange={() => setHasExternalEdits(true)}
            >
              <label className='space-y-2 md:col-span-2'>
                <span className='text-sm font-medium'>{t('addresses')}</span>
                <textarea
                  value={addresses}
                  onChange={(event) => setAddresses(event.target.value)}
                  placeholder='iggy.example.com:8090'
                  className='min-h-24 w-full rounded-md border bg-transparent px-3 py-2 font-mono text-sm'
                />
                <span className='text-muted-foreground block text-xs'>
                  {t('addresses.help')}
                </span>
              </label>
              <label className='space-y-2'>
                <span className='text-sm font-medium'>{t('username')}</span>
                <input
                  value={username}
                  onChange={(event) => setUsername(event.target.value)}
                  className='w-full rounded-md border bg-transparent px-3 py-2 text-sm'
                />
              </label>
              <label className='space-y-2'>
                <span className='text-sm font-medium'>{t('resolver')}</span>
                <select
                  value={resolver}
                  onChange={(event) => setResolver(event.target.value)}
                  className='bg-background w-full rounded-md border px-3 py-2 text-sm'
                >
                  <option value='env'>{t('resolver.env')}</option>
                  <option value='mounted_file'>{t('resolver.file')}</option>
                </select>
              </label>
              <label className='space-y-2 md:col-span-2'>
                <span className='text-sm font-medium'>{t('password.key')}</span>
                <input
                  value={passwordKey}
                  onChange={(event) => setPasswordKey(event.target.value)}
                  placeholder='RUSTOK_IGGY_PASSWORD'
                  className='w-full rounded-md border bg-transparent px-3 py-2 font-mono text-sm'
                />
                <span className='text-muted-foreground block text-xs'>
                  {t('password.key.help')}
                </span>
              </label>
              <label className='flex items-center gap-3'>
                <input
                  type='checkbox'
                  checked={tlsEnabled}
                  onChange={(event) => setTlsEnabled(event.target.checked)}
                />
                <span className='text-sm font-medium'>{t('tls')}</span>
              </label>
              {tlsEnabled && (
                <label className='space-y-2'>
                  <span className='text-sm font-medium'>
                    {t('tls.domain')}
                  </span>
                  <input
                    value={tlsDomain}
                    onChange={(event) => setTlsDomain(event.target.value)}
                    className='w-full rounded-md border bg-transparent px-3 py-2 text-sm'
                  />
                </label>
              )}
            </fieldset>
          </CardContent>
        </Card>
      )}

      <div className='flex items-center gap-4'>
        {mode === 'external' && (
          <Button onClick={saveExternal} disabled={isPending}>
            {t(isPending ? 'saving' : 'check.and.save')}
          </Button>
        )}
        {result && (
          <span
            className={
              result.ok ? 'text-sm text-green-600' : 'text-destructive text-sm'
            }
          >
            {result.message}
          </span>
        )}
      </div>
    </div>
  );
}
