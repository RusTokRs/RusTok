'use client';

import { Badge } from '@/shared/ui/shadcn/badge';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import { graphqlRequest } from '@/shared/api/graphql';
import { useRbacReadAccess } from '@/shared/lib/rbac-read-access';
import { roleHistoryHref } from '@/shared/lib/rbac-history-route';
import { useIsModuleEnabled } from '@/shared/hooks/use-enabled-modules';
import {
  useDashboardSessionScope,
  type DashboardSessionScope
} from '@/shared/hooks/use-dashboard-session-scope';
import Link from 'next/link';
import { useCallback, useEffect, useMemo, useState } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useAdminSubmission } from '@/shared/hooks/use-admin-submission';
import { toast } from '@/shared/ui/toast/store';
import { useTranslations } from '@rustok/next-fluent/client';
import { UserRoleDialog } from './user-role-dialog';

interface UserDetail {
  id: string;
  email: string;
  name: string | null;
  role: string;
  status: string;
  createdAt: string;
  tenantName: string | null;
}

const USER_QUERY = `query User($id: UUID!) { user(id: $id) { id email name role status createdAt tenantName } }`;

const UPDATE_USER_MUTATION = `
mutation UpdateUser($id: UUID!, $input: UpdateUserInput!) {
  updateUser(id: $id, input: $input) {
    id email name role status createdAt tenantName
  }
}`;

export default function UserDetailView({ userId }: { userId: string }) {
  const t = useTranslations('users');
  const { scope, loading } = useDashboardSessionScope();
  if (loading) return <p role='status'>{t('detail.loading')}</p>;
  if (!scope) return <p role='alert'>{t('toast.detail.load.error')}</p>;
  return (
    <UserDetailSession
      key={JSON.stringify([scope.key, userId])}
      userId={userId}
      scope={scope}
    />
  );
}

function UserDetailSession({
  userId,
  scope
}: {
  userId: string;
  scope: DashboardSessionScope;
}) {
  const t = useTranslations('users');
  const access = useRbacReadAccess();
  const canAssignUserRoles =
    access.canAssignUserRoles && access.scope?.key === scope.key;
  const rbacEnabled = useIsModuleEnabled('rbac');
  const canReadRoleHistory =
    rbacEnabled && access.canReadRoleHistory && access.scope?.key === scope.key;
  const { tenantSlug, tenantId, sessionId } = scope;
  const opts = useMemo(
    () => ({ tenantSlug, tenantId, expectedSessionId: sessionId }),
    [tenantSlug, tenantId, sessionId]
  );

  const [roleDialogOpen, setRoleDialogOpen] = useState(false);
  const [isEditing, setIsEditing] = useState(false);
  const [editName, setEditName] = useState('');
  const [unconfirmed, setUnconfirmed] = useState(false);
  const {
    submitting: isSaving,
    pending,
    mounted,
    submit
  } = useAdminSubmission();
  useEffect(() => {
    if (!canAssignUserRoles) setRoleDialogOpen(false);
  }, [canAssignUserRoles]);

  const loadUser = useCallback(async () => {
    const data = await graphqlRequest<
      { id: string },
      { user: UserDetail | null }
    >(USER_QUERY, { id: userId }, undefined, tenantSlug, opts);
    if (data.user && data.user.id.toLowerCase() !== userId.toLowerCase()) {
      throw new Error('User identity mismatch');
    }
    return data.user;
  }, [userId, tenantSlug, opts]);
  const { result, reload } = useAdminQuery(loadUser, {
    retainResultOnReload: false
  });
  const user = result.status === 'ready' ? result.data : null;

  const handleSave = async () => {
    if (!user || pending.current || roleDialogOpen) return;
    const trimmedName = editName.trim();
    if (trimmedName === (user.name?.trim() ?? '')) {
      setIsEditing(false);
      return;
    }
    setUnconfirmed(false);
    await submit(async () => {
      try {
        const data = await graphqlRequest<object, { updateUser: UserDetail }>(
          UPDATE_USER_MUTATION,
          { id: userId, input: { name: trimmedName } },
          undefined,
          tenantSlug,
          opts
        );
        if (
          data.updateUser?.id !== user.id ||
          data.updateUser.name !== (trimmedName || null)
        ) {
          throw new Error('User update receipt mismatch');
        }
        if (mounted.current) toast.success(t('toast.detail.update.success'));
      } catch {
        if (mounted.current) setUnconfirmed(true);
      } finally {
        if (mounted.current) {
          setIsEditing(false);
          setEditName('');
          reload();
        }
      }
    });
  };

  const handleDisable = async () => {
    if (!user || pending.current || roleDialogOpen) return;
    setUnconfirmed(false);
    await submit(async () => {
      try {
        const data = await graphqlRequest<
          { id: string; input: { status: string } },
          { updateUser: UserDetail }
        >(
          UPDATE_USER_MUTATION,
          { id: userId, input: { status: 'INACTIVE' } },
          undefined,
          tenantSlug,
          opts
        );
        if (
          data.updateUser?.id !== user.id ||
          data.updateUser.status.toUpperCase() !== 'INACTIVE'
        ) {
          throw new Error('User status receipt mismatch');
        }
        if (mounted.current)
          toast.success(t('toast.detail.deactivate.success'));
      } catch {
        if (mounted.current) setUnconfirmed(true);
      } finally {
        if (mounted.current) reload();
      }
    });
  };

  const recoveryNotice = unconfirmed ? (
    <p role='alert' className='text-destructive text-sm'>
      {t('detail.mutationUnconfirmed')}
    </p>
  ) : null;
  if (result.status === 'loading')
    return (
      <>
        {recoveryNotice}
        <p role='status'>{t('detail.loading')}</p>
      </>
    );
  if (result.status === 'error')
    return (
      <>
        {recoveryNotice}
        <p role='alert'>{t('toast.detail.load.error')}</p>
        <Button onClick={reload}>{t('detail.reload')}</Button>
      </>
    );
  if (!user)
    return (
      <>
        {recoveryNotice}
        <p role='status'>{t('detail.empty')}</p>
      </>
    );
  const historyHref =
    canReadRoleHistory && user.id === userId.toLowerCase()
      ? roleHistoryHref(user.id)
      : null;

  return (
    <div className='space-y-4'>
      {recoveryNotice}
      <div className='flex items-center gap-2'>
        <Button variant='outline' size='sm' asChild>
          <Link href='/dashboard/users'>← {t('detail.back')}</Link>
        </Button>
        {!isEditing && (
          <>
            <Button
              size='sm'
              onClick={() => {
                setEditName(user.name ?? '');
                setUnconfirmed(false);
                setIsEditing(true);
              }}
              disabled={isSaving || roleDialogOpen}
            >
              {t('detail.edit')}
            </Button>
            {canAssignUserRoles && (
              <Button
                size='sm'
                variant='outline'
                onClick={() => setRoleDialogOpen(true)}
                disabled={isSaving || roleDialogOpen}
              >
                {t('action.change.role')}
              </Button>
            )}
            {historyHref && !isSaving && !roleDialogOpen && (
              <Button variant='outline' size='sm' asChild>
                <Link href={historyHref} prefetch={false}>
                  {t('detail.roleHistory')}
                </Link>
              </Button>
            )}
            {user.status !== 'INACTIVE' && (
              <Button
                size='sm'
                variant='destructive'
                onClick={handleDisable}
                disabled={isSaving || roleDialogOpen}
              >
                {t('detail.deactivate')}
              </Button>
            )}
          </>
        )}
        {isEditing && (
          <>
            <Button size='sm' onClick={handleSave} disabled={isSaving}>
              {isSaving ? t('detail.saving') : t('detail.save')}
            </Button>
            <Button
              size='sm'
              variant='outline'
              disabled={isSaving}
              onClick={() => {
                setEditName(user.name ?? '');
                setIsEditing(false);
              }}
            >
              {t('detail.cancel')}
            </Button>
          </>
        )}
      </div>

      <Card>
        <CardHeader>
          <CardTitle>{user.name || user.email}</CardTitle>
        </CardHeader>
        <CardContent className='space-y-4'>
          {isEditing ? (
            <div className='grid gap-4 md:grid-cols-2'>
              <div>
                <Label htmlFor='edit-name'>{t('detail.name')}</Label>
                <Input
                  id='edit-name'
                  value={editName}
                  disabled={isSaving}
                  onChange={(e) => setEditName(e.target.value)}
                  placeholder={t('detail.name.placeholder')}
                />
              </div>
            </div>
          ) : (
            <div className='grid gap-3 md:grid-cols-2 lg:grid-cols-3'>
              {[
                { label: t('detail.email'), value: user.email },
                { label: t('detail.name'), value: user.name || '—' },
                { label: t('detail.role'), value: user.role },
                {
                  label: t('detail.status'),
                  value: (
                    <Badge
                      variant={
                        user.status === 'ACTIVE' ? 'default' : 'secondary'
                      }
                    >
                      {user.status}
                    </Badge>
                  )
                },
                { label: t('detail.workspace'), value: user.tenantName || '—' },
                {
                  label: t('detail.member.since'),
                  value: new Date(user.createdAt).toLocaleDateString()
                },
                {
                  label: t('detail.id'),
                  value: <span className='font-mono text-xs'>{user.id}</span>
                }
              ].map(({ label, value }) => (
                <div key={label}>
                  <p className='text-muted-foreground text-xs font-medium tracking-wider uppercase'>
                    {label}
                  </p>
                  <div className='mt-1 text-sm font-medium'>{value}</div>
                </div>
              ))}
            </div>
          )}
        </CardContent>
      </Card>
      {canAssignUserRoles && roleDialogOpen && (
        <UserRoleDialog
          userId={userId}
          scope={scope}
          onClose={() => setRoleDialogOpen(false)}
          onAssigned={() => {
            setRoleDialogOpen(false);
            reload();
          }}
        />
      )}
    </div>
  );
}
