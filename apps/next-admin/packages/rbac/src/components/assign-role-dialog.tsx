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
import { toast } from '@/shared/ui/toast/store';
import { roleMutationFailureDetail } from '../api/mutation-error';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import {
  assignUserRole,
  listAssignableUserRoles,
  type AssignUserRolePayload
} from '../api/roles';

interface AssignRoleDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  defaultRoleId?: string;
  defaultUserId?: string;
  token?: string | null;
  tenantSlug: string;
  tenantId: string;
  expectedSessionId: string;
  onSuccess?: (receipt: AssignUserRolePayload) => void;
}

const UUID_REGEX =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function AssignRoleDialog(props: AssignRoleDialogProps) {
  if (!props.open) return null;
  const draftKey = JSON.stringify([
    props.tenantSlug,
    props.tenantId,
    props.expectedSessionId,
    props.defaultUserId,
    props.defaultRoleId
  ]);
  return <AssignRoleForm key={draftKey} {...props} />;
}

function AssignRoleForm({
  open,
  onOpenChange,
  defaultRoleId,
  defaultUserId = '',
  token,
  tenantSlug,
  tenantId,
  expectedSessionId,
  onSuccess
}: AssignRoleDialogProps) {
  const t = useTranslations('rbac');
  const [userId, setUserId] = React.useState(defaultUserId);
  const [draftRoleId, setRoleId] = React.useState<string>();
  const {
    submitting: isSubmitting,
    pending,
    mounted,
    submit
  } = useAdminSubmission();

  const targetId = userId.trim().toLowerCase();
  const validUser =
    UUID_REGEX.test(targetId) &&
    targetId !== '00000000-0000-0000-0000-000000000000';
  const loadRoles = React.useCallback(
    () =>
      validUser
        ? listAssignableUserRoles(targetId, {
            token,
            tenantSlug,
            tenantId,
            expectedSessionId
          })
        : Promise.resolve([]),
    [validUser, targetId, token, tenantSlug, tenantId, expectedSessionId]
  );
  const { result, reload } = useAdminQuery(loadRoles, {
    retainResultOnReload: false
  });
  const catalogStatus = validUser ? result.status : 'idle';
  const eligibleRoles =
    validUser && result.status === 'ready' ? result.data : [];
  const selectedRole = eligibleRoles.find(
    (role) => role.id === (draftRoleId ?? defaultRoleId)
  );

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (pending.current || catalogStatus !== 'ready') return;
    const trimmedId = userId.trim();
    if (!trimmedId) {
      toast.error(t('assign.err.user.id.required'));
      return;
    }
    if (!validUser) {
      toast.error(t('assign.err.uuid.invalid'));
      return;
    }
    if (!selectedRole) {
      toast.error(t('assign.err.role.required'));
      return;
    }

    await submit(async () => {
      try {
        const receipt = await assignUserRole(
          {
            userId: targetId,
            roleId: selectedRole.id,
            roleSlug: selectedRole.slug
          },
          { token, tenantSlug, tenantId, expectedSessionId }
        );
        if (!mounted.current) return;
        toast.success(t('assign.toast.success'));
        onOpenChange(false);
        onSuccess?.(receipt);
      } catch (err: unknown) {
        if (!mounted.current) return;
        // Require a fresh catalog and explicit selection after an unconfirmed write.
        setRoleId('');
        reload();
        const detail = roleMutationFailureDetail(err);
        toast.error(
          detail
            ? t('assign.toast.error', { error: detail })
            : t('mutation-unconfirmed')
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
                onChange={(e) => {
                  setUserId(e.target.value);
                  setRoleId(undefined);
                }}
                readOnly={Boolean(defaultUserId)}
                disabled={isSubmitting}
                className='font-mono text-sm'
              />
            </div>

            <div className='grid gap-2'>
              <Label htmlFor='role-select'>{t('assign.field.role')}</Label>
              <Select
                value={selectedRole?.id ?? ''}
                onValueChange={setRoleId}
                disabled={
                  isSubmitting ||
                  catalogStatus !== 'ready' ||
                  eligibleRoles.length === 0
                }
              >
                <SelectTrigger id='role-select'>
                  <SelectValue
                    placeholder={t('assign.field.role.placeholder')}
                  />
                </SelectTrigger>
                <SelectContent>
                  {eligibleRoles.map((role) => (
                    <SelectItem key={role.id} value={role.id}>
                      <span className='font-medium'>{role.displayName}</span>
                      <span className='text-muted-foreground ml-2 font-mono text-xs'>
                        ({role.slug})
                      </span>
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              {catalogStatus === 'idle' && (
                <p className='text-muted-foreground text-xs'>
                  {t('assign.catalog.target')}
                </p>
              )}
              {catalogStatus === 'loading' && (
                <p role='status' className='text-muted-foreground text-xs'>
                  {t('assign.catalog.loading')}
                </p>
              )}
              {catalogStatus === 'error' && (
                <div className='flex items-center gap-3'>
                  <p role='alert' className='text-destructive text-xs'>
                    {t('assign.catalog.error')}
                  </p>
                  <Button
                    type='button'
                    size='sm'
                    variant='outline'
                    onClick={reload}
                  >
                    {t('btn-retry')}
                  </Button>
                </div>
              )}
              {catalogStatus === 'ready' && eligibleRoles.length === 0 && (
                <p role='status' className='text-muted-foreground text-xs'>
                  {t('assign.catalog.empty')}
                </p>
              )}
            </div>
          </div>

          <DialogFooter>
            <Button
              type='button'
              variant='outline'
              onClick={() => {
                if (!pending.current) onOpenChange(false);
              }}
              disabled={isSubmitting}
            >
              {t('btn-cancel')}
            </Button>
            <Button
              type='submit'
              disabled={
                isSubmitting || catalogStatus !== 'ready' || !selectedRole
              }
            >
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
