'use client';

import { useCallback, useState, type FormEvent } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { toast } from 'sonner';
import { AdminGraphqlGatewayError, GraphqlError } from '@/shared/api/graphql';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle
} from '@/shared/ui/shadcn/dialog';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/shared/ui/shadcn/select';
import {
  createUser,
  loadUserCreationAccess,
  loadUserCreationRoles
} from '../api/creation';
import type { CreateUserInput, CreationStatus } from '../model/user-creation';
import { parseUserDirectoryStatus } from '../model/user-status';

const DEFAULT_ROLE = 'default';

export function UserCreationAction({
  scope,
  onRefresh
}: {
  scope: DashboardSessionScope;
  onRefresh: () => void;
}) {
  const t = useTranslations('users');
  const [open, setOpen] = useState(false);
  const loadAccess = useCallback(() => loadUserCreationAccess(scope), [scope]);
  const { result, reload } = useAdminQuery(loadAccess, {
    retainResultOnReload: false
  });

  if (result.status === 'error') {
    return (
      <div className='flex items-center gap-2'>
        <p role='status' className='text-muted-foreground text-sm'>
          {t('create.accessUnavailable')}
        </p>
        <Button type='button' variant='outline' size='sm' onClick={reload}>
          {t('refresh')}
        </Button>
      </div>
    );
  }
  if (result.status !== 'ready' || !result.data.canCreate) return null;

  return (
    <div className='flex justify-end'>
      <Button type='button' onClick={() => setOpen(true)}>
        {t('create.button')}
      </Button>
      {open && (
        <UserCreationDialog
          scope={scope}
          canManage={result.data.canManage}
          onClose={() => setOpen(false)}
          onRefresh={onRefresh}
        />
      )}
    </div>
  );
}

type Failure =
  | { kind: 'invalid'; detail: string }
  | { kind: 'rejected' }
  | { kind: 'unknown' };

function creationFailure(error: unknown): Failure {
  if (error instanceof GraphqlError && error.outcome !== 'unknown') {
    if (error.code === 'BAD_USER_INPUT')
      return { kind: 'invalid', detail: error.message };
    if (
      error.outcome === 'rejected' ||
      [
        'PERMISSION_DENIED',
        'UNAUTHENTICATED',
        'NOT_FOUND',
        'CUSTOM_FIELD_VALIDATION_FAILED'
      ].includes(error.code ?? '') ||
      (error instanceof AdminGraphqlGatewayError &&
        error.dispatch === 'not-forwarded')
    ) {
      return { kind: 'rejected' };
    }
  }
  return { kind: 'unknown' };
}

function UserCreationDialog({
  scope,
  canManage,
  onClose,
  onRefresh
}: {
  scope: DashboardSessionScope;
  canManage: boolean;
  onClose: () => void;
  onRefresh: () => void;
}) {
  const t = useTranslations('users');
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [name, setName] = useState('');
  const [roleId, setRoleId] = useState(DEFAULT_ROLE);
  const [status, setStatus] = useState<CreationStatus>('ACTIVE');
  const [failure, setFailure] = useState<Failure | null>(null);
  const { mounted, pending, submitting, submit } = useAdminSubmission();
  const loadRoles = useCallback(
    () => (canManage ? loadUserCreationRoles(scope) : Promise.resolve([])),
    [canManage, scope]
  );
  const { result: roles, reload: reloadRoles } = useAdminQuery(loadRoles, {
    retainResultOnReload: false
  });
  const selected =
    canManage && roles.status === 'ready'
      ? roles.data.find((role) => role.id === roleId)
      : undefined;
  const unconfirmed = failure?.kind === 'unknown';

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (
      pending.current ||
      unconfirmed ||
      !email.trim() ||
      !password ||
      (roleId !== DEFAULT_ROLE && !selected)
    )
      return;
    const input: CreateUserInput = {
      email: email.trim(),
      password,
      name: name.trim() || undefined,
      roleTarget: selected
        ? { id: selected.id, slug: selected.slug }
        : undefined,
      status: canManage && status !== 'ACTIVE' ? status : undefined
    };
    setPassword('');
    setFailure(null);
    await submit(async () => {
      try {
        await createUser(scope, input);
      } catch (error: unknown) {
        if (!mounted.current) return;
        const failure = creationFailure(error);
        setFailure(failure);
        if (selected && failure.kind !== 'unknown') {
          setRoleId('');
          reloadRoles();
        }
        return;
      }
      if (!mounted.current) return;
      onClose();
      toast.success(t('create.confirmed'));
      onRefresh();
    });
  }

  function close() {
    if (pending.current) return;
    onClose();
    if (unconfirmed) onRefresh();
  }

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <DialogContent className='sm:max-w-[480px]'>
        <form onSubmit={save} className='space-y-4'>
          <DialogHeader>
            <DialogTitle>{t('create.title')}</DialogTitle>
            <DialogDescription>{t('create.description')}</DialogDescription>
          </DialogHeader>
          <fieldset disabled={submitting || unconfirmed} className='grid gap-4'>
            <div className='grid gap-2'>
              <Label htmlFor='create-user-email'>
                {t('create.emailLabel')}
              </Label>
              <Input
                id='create-user-email'
                type='email'
                autoComplete='off'
                required
                value={email}
                onChange={(event) => setEmail(event.target.value)}
              />
            </div>
            <div className='grid gap-2'>
              <Label htmlFor='create-user-name'>{t('create.nameLabel')}</Label>
              <Input
                id='create-user-name'
                autoComplete='off'
                value={name}
                onChange={(event) => setName(event.target.value)}
              />
            </div>
            <div className='grid gap-2'>
              <Label htmlFor='create-user-password'>
                {t('create.passwordLabel')}
              </Label>
              <Input
                id='create-user-password'
                type='password'
                autoComplete='new-password'
                required
                value={password}
                onChange={(event) => setPassword(event.target.value)}
              />
            </div>
            {canManage && (
              <>
                <div className='grid gap-2'>
                  <Label htmlFor='create-user-role'>
                    {t('create.roleLabel')}
                  </Label>
                  <Select
                    value={roleId}
                    onValueChange={setRoleId}
                    disabled={submitting || unconfirmed}
                  >
                    <SelectTrigger id='create-user-role'>
                      <SelectValue placeholder={t('create.selectRole')} />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value={DEFAULT_ROLE}>
                        {t('create.defaultRole')}
                      </SelectItem>
                      {roles.status === 'ready' &&
                        roles.data.map((role) => (
                          <SelectItem key={role.id} value={role.id}>
                            {role.displayName} ({role.slug})
                          </SelectItem>
                        ))}
                    </SelectContent>
                  </Select>
                  {roles.status === 'loading' && (
                    <p role='status' className='text-muted-foreground text-xs'>
                      {t('create.rolesLoading')}
                    </p>
                  )}
                  {roles.status === 'error' && (
                    <div className='flex items-center gap-2'>
                      <p
                        role='status'
                        className='text-muted-foreground text-xs'
                      >
                        {t('create.rolesUnavailable')}
                      </p>
                      <Button
                        type='button'
                        size='sm'
                        variant='outline'
                        onClick={reloadRoles}
                      >
                        {t('refresh')}
                      </Button>
                    </div>
                  )}
                </div>
                <div className='grid gap-2'>
                  <Label htmlFor='create-user-status'>
                    {t('create.statusLabel')}
                  </Label>
                  <Select
                    value={status}
                    disabled={submitting || unconfirmed}
                    onValueChange={(value) => {
                      const next = parseUserDirectoryStatus(value);
                      if (next) setStatus(next);
                    }}
                  >
                    <SelectTrigger id='create-user-status'>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value='ACTIVE'>
                        {t('table.status.active')}
                      </SelectItem>
                      <SelectItem value='INACTIVE'>
                        {t('table.status.inactive')}
                      </SelectItem>
                      <SelectItem value='BANNED'>
                        {t('table.status.banned')}
                      </SelectItem>
                    </SelectContent>
                  </Select>
                </div>
              </>
            )}
          </fieldset>
          {failure && (
            <p role='alert' className='text-destructive text-sm'>
              {failure.kind === 'unknown'
                ? t('create.unconfirmed')
                : failure.kind === 'invalid'
                  ? t('create.invalid', { detail: failure.detail })
                  : t('create.rejected')}
            </p>
          )}
          <DialogFooter>
            <Button
              type='button'
              variant='outline'
              disabled={submitting}
              onClick={close}
            >
              {unconfirmed ? t('create.closeAndRefresh') : t('create.cancel')}
            </Button>
            {!unconfirmed && (
              <Button
                type='submit'
                disabled={submitting || (roleId !== DEFAULT_ROLE && !selected)}
              >
                {submitting ? t('create.creating') : t('create.submit')}
              </Button>
            )}
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
