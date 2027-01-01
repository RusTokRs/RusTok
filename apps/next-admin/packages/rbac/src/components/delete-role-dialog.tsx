'use client';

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
import { IconAlertTriangle, IconLock } from '@tabler/icons-react';
import { toast } from '@/shared/ui/toast/store';
import { roleMutationFailureDetail } from '../api/mutation-error';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import { deleteRole, type RoleInfo } from '../api/roles';

interface DeleteRoleDialogProps {
  role: RoleInfo | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onUnconfirmed: () => void;
  writeBlocked: boolean;
  draftBlocked: boolean;
  onDeleted?: (roleId: string) => void;
  token?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
  expectedSessionId?: string | null;
}

export function DeleteRoleDialog({
  role,
  open,
  onOpenChange,
  onUnconfirmed,
  writeBlocked,
  draftBlocked,
  onDeleted,
  token,
  tenantSlug,
  tenantId,
  expectedSessionId
}: DeleteRoleDialogProps) {
  const t = useTranslations('rbac');
  const { submitting, pending, mounted, submit } = useAdminSubmission();

  if (!role) return null;

  // Only the super administrator role is protected from deletion; every
  // other role (including seeded defaults) is an ordinary tenant record.
  const isSuperAdmin = role.slug === 'super_admin';

  const handleDelete = async () => {
    const roleId = role.id;
    if (pending.current || writeBlocked || !roleId) return;
    if (isSuperAdmin) {
      toast.error(t('system-protected-tooltip'));
      return;
    }

    await submit(async () => {
      try {
        const result = await deleteRole(
          {
            slug: role.slug,
            roleId,
            expectedGrantSnapshot: role.grantSnapshot,
            expectedMetadataSnapshot: role.metadataSnapshot
          },
          { token, tenantSlug, tenantId, expectedSessionId }
        );
        if (!mounted.current) return;
        toast.success(t('toast-delete-success'));
        onDeleted?.(result.roleId);
        onOpenChange(false);
      } catch (err: unknown) {
        if (!mounted.current) return;
        onUnconfirmed();
        toast.error(
          roleMutationFailureDetail(err) ?? t('mutation-unconfirmed')
        );
      }
    });
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!pending.current) onOpenChange(next);
      }}
    >
      <DialogContent className='max-w-md p-6'>
        <DialogHeader>
          <div className='flex items-center gap-3'>
            <div
              className={`rounded-full p-2 ${isSuperAdmin ? 'bg-amber-500/10 text-amber-600' : 'bg-destructive/10 text-destructive'}`}
            >
              {isSuperAdmin ? (
                <IconLock className='h-5 w-5' />
              ) : (
                <IconAlertTriangle className='h-5 w-5' />
              )}
            </div>
            <div>
              <DialogTitle>
                {t('delete-dialog-title', { name: role.displayName })}
              </DialogTitle>
              <DialogDescription className='mt-1'>
                {t('delete-dialog-desc')}
              </DialogDescription>
            </div>
          </div>
        </DialogHeader>

        {isSuperAdmin ? (
          <div className='mt-2 rounded-lg border border-amber-500/30 bg-amber-500/10 p-3 text-xs text-amber-900 dark:text-amber-200'>
            {t('system-protected-tooltip')}
          </div>
        ) : (
          <div className='border-border bg-muted/40 text-muted-foreground mt-2 rounded-lg border p-3 text-xs'>
            {t('delete-dialog-warning')}
          </div>
        )}

        {draftBlocked && (
          <p role='status' className='text-sm'>
            {t('reopen-draft')}
          </p>
        )}
        <DialogFooter className='mt-4 flex gap-2 sm:justify-end'>
          <Button
            type='button'
            variant='outline'
            onClick={() => {
              if (!pending.current) onOpenChange(false);
            }}
            disabled={submitting}
            className='text-xs'
          >
            {t('btn-cancel')}
          </Button>
          <Button
            type='button'
            variant='destructive'
            onClick={handleDelete}
            disabled={submitting || writeBlocked || isSuperAdmin || !role.id}
            className='text-xs'
          >
            {submitting ? t('btn-deleting') : t('btn-delete')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
