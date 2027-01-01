'use client';

import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { CircleAlert, CircleCheck, LoaderCircle, TriangleAlert, X } from 'lucide-react';
import { Button } from '@/shared/ui/shadcn/button';
import { toastStore, type ToastEntry } from './store';

const ICONS = {
  success: CircleCheck,
  error: CircleAlert,
  warning: TriangleAlert,
  loading: LoaderCircle
};

function ToastCard({ entry, hidden, closeLabel }: {
  entry: ToastEntry;
  hidden: boolean;
  closeLabel: string;
}) {
  const [hover, setHover] = useState(false);
  const [focus, setFocus] = useState(false);
  const remaining = useRef(entry.durationMs);
  const paused = hidden || hover || focus;
  // A pending message changes into a terminal notice with a fresh lifetime.
  useEffect(() => {
    remaining.current = entry.durationMs;
  }, [entry.kind, entry.durationMs]);
  useEffect(() => {
    if (paused || remaining.current === null) return;
    const started = performance.now();
    const timer = window.setTimeout(() => toastStore.dismiss(entry.id), remaining.current);
    return () => {
      window.clearTimeout(timer);
      if (remaining.current !== null) {
        remaining.current = Math.max(0, remaining.current - (performance.now() - started));
      }
    };
  }, [entry.id, entry.kind, entry.durationMs, paused]);

  const Icon = ICONS[entry.kind];
  return (
    <li
      data-admin-toast={entry.kind}
      className='bg-popover text-popover-foreground pointer-events-auto flex items-start gap-3 rounded-lg border p-3 shadow-lg'
      onMouseEnter={() => setHover(true)}
      onMouseLeave={() => setHover(false)}
      onFocusCapture={() => setFocus(true)}
      onBlurCapture={event => {
        if (!event.currentTarget.contains(event.relatedTarget)) setFocus(false);
      }}
    >
      <Icon aria-hidden='true' className={entry.kind === 'loading'
        ? 'mt-0.5 size-5 shrink-0 animate-spin motion-reduce:animate-none'
        : entry.kind === 'error'
          ? 'text-destructive mt-0.5 size-5 shrink-0'
          : 'text-primary mt-0.5 size-5 shrink-0'} />
      <div role={entry.kind === 'error' || entry.kind === 'warning' ? 'alert' : 'status'}
        aria-atomic='true' className='min-w-0 grow break-words text-sm'>
        {entry.message}
      </div>
      <Button type='button' variant='ghost' size='icon'
        className='size-7 shrink-0'
        aria-label={closeLabel}
        onClick={() => toastStore.dismiss(entry.id)}>
        <X aria-hidden='true' />
      </Button>
    </li>
  );
}

export function Toaster() {
  const t = useTranslations('app');
  const entries = useSyncExternalStore(
    toastStore.subscribe, toastStore.getSnapshot, toastStore.getServerSnapshot
  );
  const [hidden, setHidden] = useState(false);
  useEffect(() => {
    const sync = () => setHidden(document.hidden);
    sync();
    document.addEventListener('visibilitychange', sync);
    return () => document.removeEventListener('visibilitychange', sync);
  }, []);

  return (
    <ol aria-label={t('toast.notifications')}
      className='pointer-events-none fixed inset-x-4 bottom-4 z-[100] flex flex-col-reverse gap-2 sm:inset-x-auto sm:right-4 sm:w-96'>
      {entries.slice(0, 3).map(entry => (
        <ToastCard key={entry.id} entry={entry} hidden={hidden} closeLabel={t('toast.close')} />
      ))}
    </ol>
  );
}
