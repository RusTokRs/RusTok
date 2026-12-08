'use client';

import * as React from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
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
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/shared/ui/shadcn/select';
import { toast } from 'sonner';
import { assignUserRole, type RoleInfo } from '../api/roles';

interface AssignRoleDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  roles: RoleInfo[];
  defaultRoleSlug?: string;
  defaultUserId?: string;
  token?: string | null;
  tenantSlug: string;
  tenantId: string;
  expectedSessionId: string;
  onSuccess?: () => void;
}

const UUID_REGEX =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function AssignRoleDialog(props: AssignRoleDialogProps) {
  if (!props.open) return null;
  const draftKey = JSON.stringify([
    props.tenantSlug, props.tenantId, props.expectedSessionId,
    props.defaultUserId, props.defaultRoleSlug
  ]);
  return <AssignRoleForm key={draftKey} {...props} />;
}

function AssignRoleForm({
  open,
  onOpenChange,
  roles,
  defaultRoleSlug,
  defaultUserId = '',
  token,
  tenantSlug,
  tenantId,
  expectedSessionId,
  onSuccess
}: AssignRoleDialogProps) {
  const t = useTranslations('rbac');
  const [userId, setUserId] = React.useState(defaultUserId);
  const [draftRoleSlug, setRoleSlug] = React.useState<string>();
  const [isSubmitting, setIsSubmitting] = React.useState(false);
  const submission = React.useRef(false);
  const mounted = React.useRef(false);

  React.useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  const intendedSlug = draftRoleSlug ?? defaultRoleSlug;
  const roleSlug = roles.find((role) => role.slug === intendedSlug)?.slug ?? '';

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (submission.current) return;
    const trimmedId = userId.trim();
    if (!trimmedId) {
      toast.error(t('assign.err.user.id.required'));
      return;
    }
    if (!UUID_REGEX.test(trimmedId)) {
      toast.error(t('assign.err.uuid.invalid'));
      return;
    }
    if (!roleSlug) {
      toast.error(t('assign.err.role.required'));
      return;
    }

    submission.current = true;
    setIsSubmitting(true);
    try {
      await assignUserRole(
        { userId: trimmedId, roleSlug },
        { token, tenantSlug, tenantId, expectedSessionId }
      );
      if (!mounted.current) return;
      toast.success(t('assign.toast.success'));
      onOpenChange(false);
      onSuccess?.();
    } catch (err: unknown) {
      if (!mounted.current) return;
      if (err instanceof Error) {
        toast.error(t('assign.toast.error', { error: err.message }));
      } else {
        toast.error(t('assign.toast.fail'));
      }
    } finally {
      submission.current = false;
      if (mounted.current) setIsSubmitting(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!submission.current) onOpenChange(next); }}>
      <DialogContent className='sm:max-w-[440px]'>
        <form onSubmit={handleSubmit}>
          <DialogHeader>
            <DialogTitle>{t('assign.dialog.title')}</DialogTitle>
            <DialogDescription>{t('assign.dialog.desc')}</DialogDescription>
          </DialogHeader>

          <div className='grid gap-4 py-4'>
            <div className='grid gap-2'>
              <Label htmlFor='user-id'>{t('assign.field.user.id')}</Label>
              <Input
                id='user-id'
                placeholder={t('assign.field.user.id.placeholder')}
                value={userId}
                onChange={(e) => setUserId(e.target.value)}
                readOnly={Boolean(defaultUserId)}
                disabled={isSubmitting}
                className='font-mono text-sm'
              />
            </div>

            <div className='grid gap-2'>
              <Label htmlFor='role-select'>{t('assign.field.role')}</Label>
              <Select
                value={roleSlug}
                onValueChange={setRoleSlug}
                disabled={isSubmitting || roles.length === 0}
              >
                <SelectTrigger id='role-select'>
                  <SelectValue
                    placeholder={t('assign.field.role.placeholder')}
                  />
                </SelectTrigger>
                <SelectContent>
                  {roles.map((role) => (
                    <SelectItem key={role.slug} value={role.slug}>
                      <span className='font-medium'>{role.displayName}</span>
                      <span className='text-muted-foreground ml-2 font-mono text-xs'>
                        ({role.slug})
                      </span>
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          </div>

          <DialogFooter>
            <Button
              type='button'
              variant='outline'
              onClick={() => onOpenChange(false)}
              disabled={isSubmitting}
            >
              {t('btn-cancel')}
            </Button>
            <Button type='submit' disabled={isSubmitting || !roleSlug}>
              {isSubmitting
                ? t('assign.btn.submitting')
                : t('assign.btn.submit')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
