'use client';

import { useId, useLayoutEffect, useRef, type ReactNode } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { XIcon } from 'lucide-react';
import { cn } from '@/shared/lib/utils';

type SheetProps = {
  id: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  side: 'left' | 'right';
  slot: 'sidebar' | 'infobar';
  title: string;
  description: string;
  className?: string;
  children: ReactNode;
};

// Only the controlled mobile shell panels own this component. Native modal
// top-layer focus and inertness replace Radix Dialog/RemoveScroll; the root
// shell already owns overflow-hidden and the panel owns its native scroller.
export function Sheet({
  id,
  open,
  onOpenChange,
  side,
  slot,
  title,
  description,
  className,
  children
}: SheetProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  const backdropPress = useRef(false);
  const titleId = useId();
  const descriptionId = useId();
  const t = useTranslations('app.panel');

  useLayoutEffect(() => {
    const node = dialog.current;
    if (!node) return;
    if (open && !node.open) node.showModal();
    else if (!open && node.open) node.close();
  }, [open]);

  return (
    <dialog
      id={id}
      ref={dialog}
      data-slot={slot}
      data-sidebar={slot === 'sidebar' ? 'sidebar' : undefined}
      data-infobar={slot === 'infobar' ? 'infobar' : undefined}
      data-mobile='true'
      data-side={side}
      aria-labelledby={titleId}
      aria-describedby={descriptionId}
      className={cn(
        'bg-sidebar text-sidebar-foreground fixed inset-y-0 m-0 hidden h-dvh max-h-none w-[18rem] max-w-full flex-col overflow-hidden border p-0 shadow-lg backdrop:bg-black/50 open:flex',
        side === 'left'
          ? 'right-auto left-0 border-r'
          : 'right-0 left-auto border-l',
        className
      )}
      onCancel={(event) => {
        event.preventDefault();
        onOpenChange(false);
      }}
      onClose={() => {
        if (open && !dialog.current?.open) onOpenChange(false);
      }}
      onPointerDown={(event) => {
        backdropPress.current = event.target === event.currentTarget;
      }}
      onClick={(event) => {
        if (backdropPress.current && event.target === event.currentTarget) {
          onOpenChange(false);
        }
        backdropPress.current = false;
      }}
    >
      <div className='flex min-h-0 w-full flex-1 flex-col'>
        <header className='flex shrink-0 items-center justify-between gap-2 border-b px-3 py-1'>
          <h2 id={titleId} className='text-sm font-medium'>
            {title}
          </h2>
          <p id={descriptionId} className='sr-only'>
            {description}
          </p>
          <button
            type='button'
            className='hover:bg-sidebar-accent focus-visible:ring-sidebar-ring flex size-8 shrink-0 items-center justify-center rounded-md focus-visible:ring-2'
            aria-label={t('close')}
            onClick={() => onOpenChange(false)}
          >
            <XIcon aria-hidden='true' className='size-4' />
          </button>
        </header>
        <div className='flex min-h-0 w-full flex-1 flex-col'>{children}</div>
      </div>
    </dialog>
  );
}
