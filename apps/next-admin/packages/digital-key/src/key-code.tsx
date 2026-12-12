'use client';

import { useEffect, useRef, useState } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogTitle,
  DialogTrigger
} from '@/shared/ui/shadcn/dialog';
import { revealUnit } from './inventory-api';

export function KeyCode({
  id,
  allowed,
  scope
}: {
  id: string;
  allowed: boolean;
  scope: DashboardSessionScope;
}) {
  const t = useTranslations('digital.keys');
  return (
    <div className='flex items-center gap-2'>
      <span className='font-mono' aria-label={t('maskedCode')}>
        ********
      </span>
      {allowed && <RevealCode key={id} id={id} scope={scope} />}
    </div>
  );
}

function RevealCode({
  id,
  scope
}: {
  id: string;
  scope: DashboardSessionScope;
}) {
  const t = useTranslations('digital.keys');
  const [open, setOpen] = useState(false);
  const [result, setResult] = useState<{ value: string } | { failed: true }>();
  const pending = useRef<AbortController | null>(null);

  useEffect(() => () => pending.current?.abort(), []);

  function changeOpen(next: boolean) {
    pending.current?.abort();
    pending.current = null;
    setResult(undefined);
    setOpen(next);
    if (!next) return;
    const request = new AbortController();
    pending.current = request;
    revealUnit(scope, id, request.signal).then(
      (value) => {
        if (!request.signal.aborted) setResult({ value });
      },
      () => {
        if (!request.signal.aborted) setResult({ failed: true });
      }
    );
  }

  return (
    <Dialog open={open} onOpenChange={changeOpen}>
      <DialogTrigger asChild>
        <Button type='button' variant='outline' size='sm'>
          {t('revealCode')}
        </Button>
      </DialogTrigger>
      <DialogContent aria-describedby={undefined}>
        <DialogTitle>{t('keyCode')}</DialogTitle>
        {open &&
          (result === undefined ? (
            <p role='status'>{t('loadingCode')}</p>
          ) : 'value' in result ? (
            <code className='break-all'>{result.value}</code>
          ) : (
            <p role='alert'>{t('revealFailed')}</p>
          ))}
        <DialogClose asChild>
          <Button type='button' variant='outline'>
            {t('hideCode')}
          </Button>
        </DialogClose>
      </DialogContent>
    </Dialog>
  );
}
