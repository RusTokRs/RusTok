'use client';

import * as React from 'react';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle
} from '@/shared/ui/shadcn/dialog';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import { Loader2 } from 'lucide-react';
import { toast } from '@/shared/ui/toast/store';
import { GraphqlError } from '@/shared/api/graphql';
import { isDefinitiveOwnerWriteRefusal } from '@/shared/api/owner-write-confirmation';
import type {
  ProductAttributeSummary,
  CreateProductAttributeOptionPayload
} from '../../api/types';

interface AttributeOptionsDialogProps {
  attribute: Pick<ProductAttributeSummary, 'id' | 'code' | 'label'> | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  retryScope: string;
  onCreateOption: (
    payload: CreateProductAttributeOptionPayload,
    idempotencyKey: string
  ) => Promise<void>;
}

export function AttributeOptionsDialog({
  attribute,
  open,
  onOpenChange,
  retryScope,
  onCreateOption
}: AttributeOptionsDialogProps) {
  const [isSubmitting, setIsSubmitting] = React.useState(false);
  const [label, setLabel] = React.useState('');
  const [code, setCode] = React.useState('');
  const [positionInput, setPositionInput] = React.useState('0');
  const [retryPending, setRetryPending] = React.useState(false);
  const sending = React.useRef(false);
  const attempt = React.useRef<{
    scope: string;
    key: string;
    input: CreateProductAttributeOptionPayload;
  } | null>(null);

  const handleLabelChange = (val: string) => {
    setLabel(val);
    const generatedCode = val
      .toLowerCase()
      .trim()
      .replace(/[^a-z0-9]+/g, '_')
      .replace(/^_+|_+$/g, '');
    if (
      !code ||
      code ===
        val
          .slice(0, -1)
          .toLowerCase()
          .replace(/[^a-z0-9]+/g, '_')
    ) {
      setCode(generatedCode);
    }
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!attribute || sending.current) return;
    if (
      attempt.current &&
      (attempt.current.scope !== retryScope ||
        attempt.current.input.attributeId !== attribute.id)
    ) {
      toast.error(
        'The dictionary context changed. Reopen the original context to retry.'
      );
      return;
    }
    if (!label.trim()) {
      toast.error('Option label is required');
      return;
    }
    if (!code.trim()) {
      toast.error('Option code is required');
      return;
    }
    const position = Number(positionInput);
    if (
      !/^\d+$/u.test(positionInput) ||
      !Number.isInteger(position) ||
      position < 0 ||
      position > 2147483647
    ) {
      toast.error('Position must be a non-negative whole number');
      return;
    }

    const retryingUnknown = attempt.current !== null;
    const requested = attempt.current ?? {
      scope: retryScope,
      key: crypto.randomUUID(),
      input: {
        attributeId: attribute.id,
        label: label.trim(),
        code: code.trim(),
        position
      }
    };
    attempt.current = requested;
    sending.current = true;
    setIsSubmitting(true);
    try {
      await onCreateOption(requested.input, requested.key);
      attempt.current = null;
      setRetryPending(false);
      toast.success(`Option "${label}" added to ${attribute.label}`);
      setLabel('');
      setCode('');
      setPositionInput((prev) => `${Number.parseInt(prev, 10) + 1 || 1}`);
      onOpenChange(false);
    } catch (err) {
      // On the first send, the explicit authorization rejection occurred before
      // the write. A rejection on a later retry cannot settle an earlier send.
      const permissionDenied =
        err instanceof GraphqlError && err.code === 'PERMISSION_DENIED';
      if (
        isDefinitiveOwnerWriteRefusal(err) ||
        (permissionDenied && !retryingUnknown)
      ) {
        attempt.current = null;
        setRetryPending(false);
        toast.error(
          err instanceof Error
            ? err.message
            : 'The dictionary rejected the option.'
        );
      } else {
        setRetryPending(true);
        toast.error(
          'The result is unknown. Retry the same shared dictionary request.'
        );
      }
    } finally {
      sending.current = false;
      setIsSubmitting(false);
    }
  };

  if (!attribute) return null;

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!sending.current && !attempt.current) onOpenChange(next);
      }}
    >
      <DialogContent className='sm:max-w-[450px]'>
        <form
          onSubmit={(event) => {
            event.stopPropagation();
            void handleSubmit(event);
          }}
        >
          <DialogHeader>
            <DialogTitle>Add Option to {attribute.label}</DialogTitle>
            <DialogDescription>
              Add a selectable dictionary option for attribute{' '}
              <code className='bg-muted rounded px-1 text-xs'>
                {attribute.code}
              </code>
              . This changes the shared dictionary, not the selected SKU values.
            </DialogDescription>
          </DialogHeader>

          <div className='grid gap-4 py-4'>
            <div className='space-y-1.5'>
              <Label htmlFor='opt-label'>Option Label *</Label>
              <Input
                id='opt-label'
                value={label}
                onChange={(e) => handleLabelChange(e.target.value)}
                placeholder='e.g. Red, XL, Cherry MX Brown'
                required
                disabled={isSubmitting || retryPending}
              />
            </div>

            <div className='grid grid-cols-2 gap-3'>
              <div className='space-y-1.5'>
                <Label htmlFor='opt-code'>Option Code *</Label>
                <Input
                  id='opt-code'
                  value={code}
                  onChange={(e) => setCode(e.target.value)}
                  placeholder='e.g. red, xl, cherry_mx_brown'
                  required
                  disabled={isSubmitting || retryPending}
                />
              </div>

              <div className='space-y-1.5'>
                <Label htmlFor='opt-pos'>Position</Label>
                <Input
                  id='opt-pos'
                  type='number'
                  value={positionInput}
                  onChange={(e) => setPositionInput(e.target.value)}
                  disabled={isSubmitting || retryPending}
                />
              </div>
            </div>
          </div>

          <DialogFooter>
            <Button
              type='button'
              variant='outline'
              onClick={() => onOpenChange(false)}
              disabled={isSubmitting || retryPending}
            >
              Cancel
            </Button>
            <Button type='submit' disabled={isSubmitting}>
              {isSubmitting ? (
                <>
                  <Loader2 className='mr-1.5 h-4 w-4 animate-spin' />
                  Adding...
                </>
              ) : retryPending ? (
                'Retry same request'
              ) : (
                'Add Option'
              )}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
