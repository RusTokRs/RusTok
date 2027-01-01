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
import { Input } from '@/shared/ui/shadcn/input';
import { Button } from '@/shared/ui/shadcn/button';
import { Badge } from '@/shared/ui/shadcn/badge';
import { toast } from '@/shared/ui/toast/store';
import { roleMutationFailureDetail } from '../api/mutation-error';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import {
  updateRole,
  type PlatformPermissionItem,
  type RoleInfo
} from '../api/roles';
import { PermissionMatrix } from './permission-matrix';
import {
  changedPermissionSet,
  rolePermissionSelection
} from '../permission-selection';

interface EditRoleDialogProps {
  role: RoleInfo | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onUnconfirmed: () => void;
  writeBlocked: boolean;
  draftBlocked: boolean;
  platformPermissions: PlatformPermissionItem[];
  onUpdated?: (role: RoleInfo) => void;
  token?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
  expectedSessionId?: string | null;
}

export function EditRoleDialog({
  role,
  open,
  onOpenChange,
  onUnconfirmed,
  writeBlocked,
  draftBlocked,
  platformPermissions,
  onUpdated,
  token,
  tenantSlug,
  tenantId,
  expectedSessionId
}: EditRoleDialogProps) {
  const t = useTranslations('rbac');
  const [name, setName] = React.useState('');
  const [description, setDescription] = React.useState('');
  const [selectedPermissions, setSelectedPermissions] = React.useState<
    string[]
  >([]);
  const { submitting, pending, mounted, submit } = useAdminSubmission();

  React.useEffect(() => {
    if (open && role) {
      setName(role.displayName);
      setDescription(role.description || '');
      setSelectedPermissions(
        rolePermissionSelection(
          role.permissions,
          role.inactivePermissions ?? []
        )
      );
    }
  }, [open, role]);

  if (!role) return null;

  const isSuperAdmin = role.slug === 'super_admin';
  const isSystem = Boolean(role.isSystem);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const roleId = role.id;
    if (pending.current || writeBlocked || !roleId) return;
    const cleanName = name.trim();

    if (!cleanName) {
      toast.error(t('toast-error'));
      return;
    }

    const permissionPatch = isSuperAdmin
      ? undefined
      : changedPermissionSet(
          rolePermissionSelection(
            role.permissions,
            role.inactivePermissions ?? []
          ),
          selectedPermissions
        );
    const cleanDescription = description.trim();
    const namePatch =
      cleanName === role.displayName.trim() ? undefined : cleanName;
    const descriptionPatch =
      cleanDescription === (role.description ?? '').trim()
        ? undefined
        : cleanDescription || null;

    if (
      namePatch === undefined &&
      descriptionPatch === undefined &&
      permissionPatch === undefined
    ) {
      onOpenChange(false);
      return;
    }

    await submit(async () => {
      try {
        const result = await updateRole(
          {
            slug: role.slug,
            roleId,
            name: namePatch,
            description: descriptionPatch,
            permissions: permissionPatch,
            expectedGrantSnapshot: role.grantSnapshot,
            expectedMetadataSnapshot: role.metadataSnapshot
          },
          { token, tenantSlug, tenantId, expectedSessionId }
        );

        if (!mounted.current) return;
        toast.success(t('toast-update-success'));
        onUpdated?.(result.role);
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
      <DialogContent className='flex max-h-[90vh] max-w-4xl flex-col overflow-hidden p-6'>
        <DialogHeader>
          <div className='flex items-center gap-2'>
            <DialogTitle>
              {t('edit-dialog-title', { name: role.displayName })}
            </DialogTitle>
            <Badge
              variant={isSystem ? 'secondary' : 'outline'}
              className='text-xs'
            >
              {isSystem ? t('badge-system') : t('badge-custom')}
            </Badge>
          </div>
          <DialogDescription>{t('edit-dialog-desc')}</DialogDescription>
        </DialogHeader>

        <form
          onSubmit={handleSubmit}
          className='flex min-h-0 flex-1 flex-col space-y-4'
        >
          {/* Metadata Fields */}
          <div className='grid grid-cols-1 gap-4 pt-2 sm:grid-cols-2'>
            <div className='space-y-1.5'>
              <label className='text-foreground text-xs font-medium'>
                {t('field-name')} *
              </label>
              <Input
                placeholder={t('field-name-placeholder')}
                value={name}
                onChange={(e) => setName(e.target.value)}
                required
                disabled={submitting}
                className='h-9 text-xs'
              />
            </div>

            <div className='space-y-1.5'>
              <label className='text-foreground text-xs font-medium'>
                {t('field-slug')}
              </label>
              <Input
                value={role.slug}
                disabled
                className='bg-muted/50 h-9 cursor-not-allowed font-mono text-xs'
              />
            </div>

            <div className='space-y-1.5 sm:col-span-2'>
              <label className='text-foreground text-xs font-medium'>
                {t('field-description')}
              </label>
              <Input
                placeholder={t('field-description-placeholder')}
                value={description}
                disabled={submitting}
                onChange={(e) => setDescription(e.target.value)}
                className='h-9 text-xs'
              />
            </div>
          </div>

          {/* Matrix Section */}
          <div className='min-h-0 flex-1 border-t pt-3'>
            <div className='text-muted-foreground mb-2 text-xs font-semibold tracking-wider uppercase'>
              {t('matrix-title')}
            </div>
            <PermissionMatrix
              permissions={platformPermissions}
              selectedPermissions={selectedPermissions}
              onChange={setSelectedPermissions}
              disabled={submitting}
              isSuperAdmin={isSuperAdmin}
            />
          </div>

          {draftBlocked && (
            <p role='status' className='text-sm'>
              {t('reopen-draft')}
            </p>
          )}
          <DialogFooter className='border-t pt-3'>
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
              type='submit'
              disabled={submitting || writeBlocked || !role.id}
              className='text-xs'
            >
              {submitting ? t('btn-saving') : t('btn-save')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
