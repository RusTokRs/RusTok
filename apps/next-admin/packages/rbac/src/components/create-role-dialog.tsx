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
import { toast } from 'sonner';
import { roleMutationFailureDetail } from '../api/mutation-error';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import {
  createRole,
  type PlatformPermissionItem,
  type RoleInfo
} from '../api/roles';
import { PermissionMatrix } from './permission-matrix';

interface CreateRoleDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onUnconfirmed: () => void;
  writeBlocked: boolean;
  draftBlocked: boolean;
  platformPermissions: PlatformPermissionItem[];
  onCreated?: (role: RoleInfo) => void;
  token?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
  expectedSessionId?: string | null;
}

export function CreateRoleDialog({
  open,
  onOpenChange,
  onUnconfirmed,
  writeBlocked,
  draftBlocked,
  platformPermissions,
  onCreated,
  token,
  tenantSlug,
  tenantId,
  expectedSessionId
}: CreateRoleDialogProps) {
  const t = useTranslations('rbac');
  const [name, setName] = React.useState('');
  const [slug, setSlug] = React.useState('');
  const [slugManuallyEdited, setSlugManuallyEdited] = React.useState(false);
  const [description, setDescription] = React.useState('');
  const [selectedPermissions, setSelectedPermissions] = React.useState<
    string[]
  >([]);
  const { submitting, pending, mounted, submit } = useAdminSubmission();

  // Auto-slug from name
  const handleNameChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    const nextName = e.target.value;
    setName(nextName);
    if (!slugManuallyEdited) {
      const derived = nextName
        .toLowerCase()
        .trim()
        .replace(/\s+/g, '_')
        .replace(/[^a-z0-9_-]/g, '');
      setSlug(derived);
    }
  };

  const handleSlugChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    setSlugManuallyEdited(true);
    setSlug(
      e.target.value
        .toLowerCase()
        .replace(/\s+/g, '_')
        .replace(/[^a-z0-9_-]/g, '')
    );
  };

  const resetForm = () => {
    setName('');
    setSlug('');
    setSlugManuallyEdited(false);
    setDescription('');
    setSelectedPermissions([]);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (pending.current || writeBlocked) return;
    const cleanName = name.trim();
    const cleanSlug = slug.trim().toLowerCase();

    if (!cleanName) {
      toast.error('Role name is required');
      return;
    }
    if (cleanSlug.length < 2) {
      toast.error('Role slug must be at least 2 characters');
      return;
    }

    const reserved = ['super_admin', 'admin', 'manager', 'customer'];
    if (reserved.includes(cleanSlug)) {
      toast.error(`'${cleanSlug}' is a reserved platform built-in role slug`);
      return;
    }

    await submit(async () => {
      try {
        const result = await createRole(
          {
            name: cleanName,
            slug: cleanSlug,
            description: description.trim() || undefined,
            permissions: selectedPermissions
          },
          { token, tenantSlug, tenantId, expectedSessionId }
        );

        if (!mounted.current) return;
        if (result.success && result.role) {
          toast.success(t('toast-create-success'));
          onCreated?.(result.role);
          resetForm();
          onOpenChange(false);
        } else {
          onUnconfirmed();
          toast.error(t('mutation-unconfirmed'));
        }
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
        if (pending.current) return;
        if (!next) resetForm();
        onOpenChange(next);
      }}
    >
      <DialogContent className='flex max-h-[90vh] max-w-4xl flex-col overflow-hidden p-6'>
        <DialogHeader>
          <DialogTitle>{t('create-dialog-title')}</DialogTitle>
          <DialogDescription>{t('create-dialog-desc')}</DialogDescription>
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
                onChange={handleNameChange}
                required
                disabled={submitting}
                className='h-9 text-xs'
              />
            </div>

            <div className='space-y-1.5'>
              <label className='text-foreground text-xs font-medium'>
                {t('field-slug')} *
              </label>
              <Input
                placeholder={t('field-slug-placeholder')}
                value={slug}
                onChange={handleSlugChange}
                required
                disabled={submitting}
                className='h-9 font-mono text-xs'
              />
              <p className='text-muted-foreground text-[10px]'>
                {t('field-slug-help')}
              </p>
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
            />
          </div>

          {draftBlocked && <p role='status' className='text-sm'>{t('reopen-draft')}</p>}
          <DialogFooter className='border-t pt-3'>
            <Button
              type='button'
              variant='outline'
              onClick={() => {
                if (pending.current) return;
                resetForm();
                onOpenChange(false);
              }}
              disabled={submitting}
              className='text-xs'
            >
              {t('btn-cancel')}
            </Button>
            <Button type='submit' disabled={submitting || writeBlocked} className='text-xs'>
              {submitting ? t('btn-saving') : t('btn-create')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
