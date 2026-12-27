'use client';

import { useRef, useState } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import { Checkbox } from '@/shared/ui/shadcn/checkbox';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/shared/ui/shadcn/select';
import {
  changeSchedule,
  getScheduleSettings,
  type ScheduleChange,
  type ScheduleSettings
} from '../api/backup';
import {
  scheduleDraft,
  reviewedChange,
  draftFromChange,
  type ScheduleDraft
} from '../model/schedule';

export function ScheduleEditor({
  scope,
  onChanged
}: {
  scope: Parameters<typeof getScheduleSettings>[0];
  onChanged: () => void;
}) {
  const t = useTranslations('backup');
  const [settings, setSettings] = useState<ScheduleSettings | null>(null);
  const [draft, setDraft] = useState<ScheduleDraft | null>(null);
  const [pending, setPending] = useState<ScheduleChange | null>(null);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState('');
  // Synchronous lease protects against duplicate click before React rerender.
  const lease = useRef(false);
  const attempt = useRef<ScheduleChange | null>(null);

  async function observe() {
    setSettings(null);
    setDraft(null);
    try {
      const observed = await getScheduleSettings(scope);
      setSettings(observed);
      setDraft(
        attempt.current
          ? draftFromChange(attempt.current)
          : scheduleDraft(observed)
      );
    } catch (error) {
      setNotice(error instanceof Error ? error.message : 'unavailable');
    }
  }
  async function refresh() {
    if (lease.current) return;
    lease.current = true;
    setBusy(true);
    setNotice('');
    try {
      await observe();
    } finally {
      lease.current = false;
      setBusy(false);
    }
  }
  async function save() {
    if (lease.current || !settings || !draft) return;
    const retrying = attempt.current !== null;
    const exact =
      attempt.current ?? reviewedChange(settings, draft, crypto.randomUUID());
    if (!exact) {
      setNotice('invalid');
      return;
    }
    lease.current = true;
    attempt.current = exact;
    setPending(exact);
    setBusy(true);
    setNotice('');
    try {
      await changeSchedule(scope, exact);
      attempt.current = null;
      setPending(null);
      setNotice('saved');
    } catch (error) {
      const code = error instanceof Error ? error.message : 'unavailable';
      if (code !== 'unavailable' && !retrying) {
        attempt.current = null;
        setPending(null);
      }
      setNotice(code);
    } finally {
      // Never adopt the mutation receipt as the latest state: another
      // operator may have advanced the revision. Preserve an uncertain UUID.
      await observe();
      onChanged();
      lease.current = false;
      setBusy(false);
    }
  }
  const update = <K extends keyof ScheduleDraft>(
    key: K,
    value: ScheduleDraft[K]
  ) => setDraft((current) => (current ? { ...current, [key]: value } : null));
  const locked = busy || pending !== null;
  const message =
    pending && !busy
      ? t('schedule-uncertain')
      : notice === 'forbidden'
        ? t('schedule-forbidden')
        : notice === 'invalid'
          ? t('schedule-invalid')
          : notice === 'conflict'
            ? t('schedule-conflict')
            : notice === 'unavailable'
              ? t('unavailable')
              : notice === 'saved'
                ? t('schedule-saved')
                : '';
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('schedule-edit')}</CardTitle>
      </CardHeader>
      <CardContent className='space-y-3'>
        <Button
          variant='outline'
          onClick={() => void refresh()}
          disabled={busy}
        >
          {t('schedule-load')}
        </Button>
        {message && (
          <p role={notice === 'saved' && !pending ? 'status' : 'alert'}>
            {message}
          </p>
        )}
        {settings &&
          draft &&
          (settings.enrolledVaultIds.length === 0 ? (
            <p role='status'>{t('schedule-no-vault')}</p>
          ) : (
            <>
              <p className='text-muted-foreground text-sm'>
                {t('schedule-note')}
              </p>
              {pending && (
                <div className='text-sm'>
                  <p>{t('schedule-current')}</p>
                  {settings.schedule ? (
                    <dl className='grid grid-cols-[1fr_auto] gap-2'>
                      <dt>{t('schedule-revision')}</dt>
                      <dd>{settings.schedule.revision}</dd>
                      <dt>{t('status')}</dt>
                      <dd>
                        {settings.schedule.enabled ? t('enabled') : t('paused')}
                      </dd>
                      <dt>{t('schedule-first')}</dt>
                      <dd>{scheduleDraft(settings).firstDueUtc}</dd>
                      <dt>{t('interval')}</dt>
                      <dd>{settings.schedule.intervalHours}</dd>
                      <dt>{t('schedule-vault')}</dt>
                      <dd className='break-all'>{settings.schedule.vaultId}</dd>
                    </dl>
                  ) : (
                    <p>{t('unconfigured')}</p>
                  )}
                </div>
              )}
              <fieldset disabled={locked} className='space-y-3'>
                <div className='flex items-center gap-2'>
                  <Checkbox
                    id='backup-schedule-enabled'
                    checked={draft.enabled}
                    onCheckedChange={(v) => update('enabled', v === true)}
                    disabled={locked}
                  />
                  <Label htmlFor='backup-schedule-enabled'>
                    {t('schedule-enable')}
                  </Label>
                </div>
                <div className='space-y-1'>
                  <Label htmlFor='backup-schedule-first'>
                    {t('schedule-first')}
                  </Label>
                  <Input
                    id='backup-schedule-first'
                    type='datetime-local'
                    step={1}
                    value={draft.firstDueUtc}
                    onChange={(e) => update('firstDueUtc', e.target.value)}
                  />
                </div>
                <div className='space-y-1'>
                  <Label htmlFor='backup-schedule-interval'>
                    {t('interval')}
                  </Label>
                  <Input
                    id='backup-schedule-interval'
                    type='number'
                    min={1}
                    max={168}
                    value={draft.interval}
                    onChange={(e) => update('interval', e.target.value)}
                  />
                </div>
                <div className='space-y-1'>
                  <Label htmlFor='backup-schedule-vault'>
                    {t('schedule-vault')}
                  </Label>
                  <Select
                    value={draft.vaultId}
                    onValueChange={(v) => update('vaultId', v)}
                    disabled={locked}
                  >
                    <SelectTrigger id='backup-schedule-vault'>
                      <SelectValue placeholder={t('schedule-vault-select')} />
                    </SelectTrigger>
                    <SelectContent>
                      {settings.enrolledVaultIds.map((id) => (
                        <SelectItem key={id} value={id}>
                          {id}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
              </fieldset>
              <Button
                disabled={
                  busy ||
                  (!pending && !reviewedChange(settings, draft, 'preview'))
                }
                onClick={() => void save()}
              >
                {pending ? t('schedule-retry') : t('schedule-save')}
              </Button>
              {pending && (
                <Button
                  variant='outline'
                  disabled={busy}
                  onClick={() => {
                    if (lease.current) return;
                    attempt.current = null;
                    setPending(null);
                    setDraft(scheduleDraft(settings));
                    setNotice('');
                  }}
                >
                  {t('schedule-discard')}
                </Button>
              )}
            </>
          ))}
      </CardContent>
    </Card>
  );
}
