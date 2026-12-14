'use client';

import { IggyConnectorSettings } from '@rustok/iggy-connector-admin/settings';
import { useTranslations } from '@rustok/next-fluent/client';
import { useState, useTransition } from 'react';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/shared/ui/shadcn/select';
import {
  saveEventDeliveryProfile,
  type EventDeliveryConfiguration,
  type EventsStatus,
  type GqlOpts
} from '../api/events';
import {
  canSaveProfile,
  deliveryProfile,
  deliveryProfiles,
  formatSaveOutcomeKey,
  isRestartRequired
} from './events-model';

interface EventsFormProps {
  status: EventsStatus;
  configuration: EventDeliveryConfiguration;
  opts: GqlOpts;
  onSaved: () => void;
}

export function EventsForm({
  status,
  configuration,
  opts,
  onSaved
}: EventsFormProps) {
  const t = useTranslations('events');
  const [isPending, startTransition] = useTransition();
  const [profile, setProfile] = useState(configuration.desiredProfile);
  const [iggyReady, setIggyReady] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; msg?: string } | null>(
    null
  );

  const selectedProfile = deliveryProfile(profile);
  const activeProfile = deliveryProfile(configuration.activeProfile);
  const desiredProfile = deliveryProfile(configuration.desiredProfile);
  const restartRequired = isRestartRequired(
    profile,
    configuration.activeProfile,
    configuration.restartRequired
  );

  const canSave = canSaveProfile(profile, configuration, iggyReady);
  const selectableProfile = deliveryProfiles.some(
    (option) => option.value === profile
  );

  function selectProfile(nextProfile: string) {
    if (nextProfile === profile) return;
    setProfile(nextProfile);
    setIggyReady(false);
    setResult(null);
  }

  function handleSave() {
    if (!canSave || isPending) return;
    startTransition(async () => {
      try {
        const saved = await saveEventDeliveryProfile(profile, opts);
        const outcomeKey = formatSaveOutcomeKey(saved.restartRequired);
        setResult({
          ok: true,
          msg: t(outcomeKey)
        });
        onSaved();
      } catch (error) {
        setResult({ ok: false, msg: String(error) });
      }
    });
  }

  return (
    <div className='space-y-6'>
      <Card>
        <CardHeader>
          <CardTitle className='text-base'>{t('transport.label')}</CardTitle>
        </CardHeader>
        <CardContent className='space-y-3'>
          <Select
            value={selectableProfile ? profile : ''}
            onValueChange={selectProfile}
            disabled={isPending}
          >
            <SelectTrigger aria-label={t('transport.label')} className='w-80'>
              <SelectValue
                placeholder={
                  selectedProfile ? t(selectedProfile.label) : profile
                }
              />
            </SelectTrigger>
            <SelectContent>
              {deliveryProfiles.map((option) => (
                <SelectItem key={option.value} value={option.value}>
                  {t(option.label)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          {selectedProfile && (
            <p className='text-sm font-medium'>{t(selectedProfile.route)}</p>
          )}
          <p className='text-muted-foreground text-sm'>{t('transport.help')}</p>
          {profile === 'outbox' && configuration.activeProfile === 'iggy' && (
            <p className='text-muted-foreground text-sm'>
              {t('transport.reverseCutoverRequired')}
            </p>
          )}
          {restartRequired && (
            <p className='text-xs text-amber-600'>
              {t('transport.restartRequired')}
            </p>
          )}
        </CardContent>
      </Card>

      {profile === 'iggy' && (
        <>
          {!configuration.iggyJournalReady && (
            <p className='text-muted-foreground text-sm'>
              {t('transport.iggyJournalRequired')}
            </p>
          )}
          <IggyConnectorSettings onReadinessChange={setIggyReady} />
          {!iggyReady && (
            <p className='text-muted-foreground text-sm'>
              {t('iggyConfiguration.description')}
            </p>
          )}
        </>
      )}

      <div className='flex items-center gap-4'>
        <Button onClick={handleSave} disabled={isPending || !canSave}>
          {isPending ? t('saving') : t('save')}
        </Button>
        {result?.ok && (
          <span className='text-sm text-green-600'>
            {result.msg ?? t('saved')}
          </span>
        )}
        {result && !result.ok && (
          <span className='text-destructive text-sm'>
            {result.msg ?? t('error')}
          </span>
        )}
      </div>

      <Card>
        <CardHeader>
          <CardTitle className='text-base'>{t('status.title')}</CardTitle>
        </CardHeader>
        <CardContent>
          <dl className='grid max-w-md grid-cols-2 gap-x-4 gap-y-2 text-sm'>
            <dt className='text-muted-foreground'>
              {t('status.activeProfile')}
            </dt>
            <dd className='font-medium'>
              {activeProfile
                ? t(activeProfile.label)
                : configuration.activeProfile}
            </dd>
            <dt className='text-muted-foreground'>
              {t('status.desiredProfile')}
            </dt>
            <dd className='font-medium'>
              {desiredProfile
                ? t(desiredProfile.label)
                : configuration.desiredProfile}
            </dd>
            <dt className='text-muted-foreground'>{t('status.activeRoute')}</dt>
            <dd className='font-medium'>
              {configuration.activeRouteReady == null
                ? t('status.routeNotStarted')
                : configuration.activeRouteReady
                  ? t('status.routeReady')
                  : t('status.routeUnavailable')}
            </dd>
            {status.pendingEvents !== null && (
              <>
                <dt className='text-muted-foreground'>
                  {t('status.pendingEvents')}
                </dt>
                <dd className='font-medium'>{status.pendingEvents}</dd>
              </>
            )}
            {status.dlqEvents !== null && (
              <>
                <dt className='text-muted-foreground'>
                  {t('status.dlqEvents')}
                </dt>
                <dd className='font-medium'>{status.dlqEvents}</dd>
              </>
            )}
          </dl>
        </CardContent>
      </Card>
    </div>
  );
}
