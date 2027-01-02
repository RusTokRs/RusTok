'use client';

import * as React from 'react';
import { cn } from '@/shared/lib/utils';
import { buttonVariants } from '@/shared/ui/shadcn/button';

type AlertDialogContextValue = {
  open: boolean;
  requestClose: () => void;
  titleId: string;
  descriptionId: string;
};

const AlertDialogContext = React.createContext<AlertDialogContextValue | null>(null);

function useAlertDialog() {
  const context = React.useContext(AlertDialogContext);
  if (!context) throw new Error('Alert dialog content requires its owner.');
  return context;
}

// Confirmation state is controlled by the module that owns the mutation.
function AlertDialog({
  open,
  onOpenChange,
  children
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  children: React.ReactNode;
}) {
  const titleId = React.useId();
  const descriptionId = React.useId();
  return (
    <AlertDialogContext.Provider value={{
      open, requestClose: () => onOpenChange(false), titleId, descriptionId
    }}>
      {children}
    </AlertDialogContext.Provider>
  );
}

function AlertDialogContent({
  className,
  children
}: {
  className?: string;
  children: React.ReactNode;
}) {
  const { open, requestClose, titleId, descriptionId } = useAlertDialog();
  const dialog = React.useRef<HTMLDialogElement>(null);

  React.useLayoutEffect(() => {
    const node = dialog.current;
    if (!node) return;
    if (open && !node.open) {
      node.showModal();
      // Initial focus is always the non-destructive action.
      node.querySelector<HTMLButtonElement>('[data-slot="alert-dialog-cancel"]')?.focus();
    }
    // Close even when a module conditionally removes its dialog; the browser
    // restores focus to the prior control when it still exists and is enabled.
    return () => {
      if (node.open) node.close();
    };
  }, [open]);

  return (
    <dialog
      ref={dialog}
      role='alertdialog'
      aria-modal='true'
      aria-labelledby={titleId}
      aria-describedby={descriptionId}
      data-slot='alert-dialog-content'
      className={cn(
        'bg-background fixed inset-0 m-auto hidden w-full max-h-[calc(100dvh-2rem)] max-w-[calc(100%-2rem)] gap-4 overflow-y-auto rounded-lg border p-6 shadow-lg backdrop:bg-black/50 open:grid sm:max-w-lg',
        className
      )}
      onCancel={(event) => {
        event.preventDefault();
        requestClose();
      }}
    >
      {open ? children : null}
    </dialog>
  );
}

function AlertDialogHeader({
  className,
  ...props
}: React.ComponentProps<'div'>) {
  return (
    <div
      data-slot='alert-dialog-header'
      className={cn('flex flex-col gap-2 text-center sm:text-left', className)}
      {...props}
    />
  );
}

function AlertDialogFooter({
  className,
  ...props
}: React.ComponentProps<'div'>) {
  return (
    <div
      data-slot='alert-dialog-footer'
      className={cn(
        'flex flex-col-reverse gap-2 sm:flex-row sm:justify-end',
        className
      )}
      {...props}
    />
  );
}

function AlertDialogTitle({ className, ...props }: React.ComponentProps<'h2'>) {
  const { titleId } = useAlertDialog();
  return (
    <h2
      {...props}
      id={titleId}
      data-slot='alert-dialog-title'
      className={cn('text-lg font-semibold', className)}
    />
  );
}

function AlertDialogDescription({ className, ...props }: React.ComponentProps<'p'>) {
  const { descriptionId } = useAlertDialog();
  return (
    <p
      {...props}
      id={descriptionId}
      data-slot='alert-dialog-description'
      className={cn('text-muted-foreground text-sm', className)}
    />
  );
}

function AlertDialogCancel({
  className,
  ...props
}: Omit<React.ComponentProps<'button'>, 'type' | 'onClick'>) {
  const { requestClose } = useAlertDialog();
  return (
    <button
      {...props}
      data-slot='alert-dialog-cancel'
      type='button'
      className={cn(buttonVariants({ variant: 'outline' }), className)}
      onClick={requestClose}
    />
  );
}

export {
  AlertDialog,
  AlertDialogContent,
  AlertDialogHeader,
  AlertDialogFooter,
  AlertDialogTitle,
  AlertDialogDescription,
  AlertDialogCancel
};
