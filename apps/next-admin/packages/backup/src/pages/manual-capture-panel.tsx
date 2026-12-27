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
import {
  getManualSettings,
  requestManualCapture,
  getManualStatus,
  cancelManualCapture
} from '../api/backup';
import {
  emptyManualView,
  canEditManual,
  editManual,
  manualId,
  manualObserved,
  canSubmitManual,
  canCancelManual,
  beginManual,
  acceptManualStatus,
  failManual,
  type ManualAction
} from '../model/manual';

export function ManualCapturePanel({
  scope,
  onPublished
}: {
  scope: Parameters<typeof getManualSettings>[0];
  onPublished: () => void;
}) {
  const t = useTranslations('backup');
  const [view, setView] = useState(emptyManualView);
  const [busy, setBusy] = useState(false);
  // The keyed parent resets this workspace on a session change. The ref
  // prevents concurrent actions before React has rendered the busy flag.
  const lease = useRef(false);
  async function perform(action: ManualAction) {
    if (lease.current) return;
    const next = beginManual(
      view,
      action,
      action === 'submit' && !view.attempt ? crypto.randomUUID() : ''
    );
    if (!next) return;
    lease.current = true;
    setBusy(true);
    setView(next.view);
    const operation = next.operation;
    try {
      if (operation.kind === 'load') {
        const settings = await getManualSettings(scope);
        setView({ ...next.view, settings });
      } else {
        const status =
          operation.kind === 'submit'
            ? await requestManualCapture(scope, operation.request)
            : operation.kind === 'observe'
              ? await getManualStatus(scope, operation.id, operation.vault)
              : await cancelManualCapture(scope, operation.id, operation.vault);
        setView(acceptManualStatus(next.view, status));
        if (status.state === 'PUBLISHED') onPublished();
      }
    } catch (error) {
      setView(
        failManual(
          next.view,
          operation,
          error instanceof Error ? error.message : 'unavailable'
        )
      );
    } finally {
      lease.current = false;
      setBusy(false);
    }
  }
  const observed = manualObserved(view);
  const statusLabel = observed
    ? {
        PENDING: t('manual-pending'),
        CLAIMED: t('manual-claimed'),
        PUBLISHED: t('manual-published'),
        ABANDONED: t('manual-abandoned'),
        CANCELLED: t('manual-cancelled'),
        EXPIRED: t('manual-expired')
      }[observed.state]
    : '';
  const errors: Record<string, string> = {
    forbidden: t('schedule-forbidden'),
    invalid: t('manual-invalid'),
    'not-found': t('manual-not-found'),
    conflict: t('manual-conflict')
  };
  const error = view.error
    ? (errors[view.error] ?? t('manual-unavailable'))
    : '';
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('manual-title')}</CardTitle>
      </CardHeader>
      <CardContent className='space-y-3'>
        <p className='text-muted-foreground text-sm'>{t('manual-note')}</p>
        <Button
          variant='outline'
          disabled={busy}
          onClick={() => void perform('load')}
        >
          {t('manual-load')}
        </Button>
        {view.settings && (
          <p className='text-sm break-all'>
            {t('manual-vault')}: {view.settings.vaultId}
          </p>
        )}
        <div className='space-y-1'>
          <Label htmlFor='backup-manual-request-id'>{t('manual-id')}</Label>
          <Input
            id='backup-manual-request-id'
            value={view.input}
            disabled={busy || !canEditManual(view)}
            onChange={(event) => {
              const value = event.target.value;
              if (!lease.current)
                setView((current) => editManual(current, value));
            }}
          />
        </div>
        {manualId(view) && (
          <p className='text-sm break-all'>
            {t('manual-keep-id')}: <code>{view.input}</code>
          </p>
        )}
        {view.attempt && !busy && <p role='alert'>{t('manual-uncertain')}</p>}
        {error && (
          <p role='alert' className='text-destructive'>
            {error}
          </p>
        )}
        {observed && (
          <dl className='grid grid-cols-[1fr_auto] gap-2 text-sm'>
            <dt>{t('status')}</dt>
            <dd>{statusLabel}</dd>
            <dt>{t('manual-vault')}</dt>
            <dd className='break-all'>{observed.vaultId}</dd>
            <dt>{t('manual-accepted')}</dt>
            <dd>{observed.acceptedEpoch}</dd>
            <dt>{t('manual-expires')}</dt>
            <dd>{observed.expiresEpoch}</dd>
            {observed.claimId && (
              <>
                <dt>{t('manual-claim')}</dt>
                <dd className='break-all'>{observed.claimId}</dd>
              </>
            )}
            {observed.archiveSha256 && (
              <>
                <dt>{t('manual-archive')}</dt>
                <dd className='break-all'>{observed.archiveSha256}</dd>
              </>
            )}
          </dl>
        )}
        <div className='flex flex-wrap gap-2'>
          {canSubmitManual(view) && (
            <Button disabled={busy} onClick={() => void perform('submit')}>
              {view.attempt ? t('manual-retry') : t('manual-create')}
            </Button>
          )}
          <Button
            variant='outline'
            disabled={busy || !manualId(view)}
            onClick={() => void perform('observe')}
          >
            {t('manual-check')}
          </Button>
          {canCancelManual(view) && (
            <Button
              variant='outline'
              disabled={busy}
              onClick={() => void perform('cancel')}
            >
              {t('manual-cancel')}
            </Button>
          )}
          {canEditManual(view) && view.input && (
            <Button
              variant='outline'
              disabled={busy}
              onClick={() => setView((current) => editManual(current, ''))}
            >
              {t('manual-clear')}
            </Button>
          )}
        </div>
      </CardContent>
    </Card>
  );
}
