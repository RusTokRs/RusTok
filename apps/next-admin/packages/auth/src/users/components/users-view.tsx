'use client';

import {
  useDashboardSessionScope,
  type DashboardSessionScope
} from '@/shared/hooks/use-dashboard-session-scope';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useCallback } from 'react';
import { useSearchParams } from 'next/navigation';
import type { UsersResponse } from '@/entities/user';
import { parseAsPositiveSafeInteger } from '@/shared/lib/parsers';
import { USERS_DEFAULT_PAGE_SIZE, UsersTable } from './users-table';
import { parseUserDirectoryStatus } from '../model/user-status';
import { Button } from '@/shared/ui/shadcn/button';
import { useUsersAccess } from '../access';
import { UserCreationAction } from './user-creation-action';
import { UserInvitations } from './user-invitations';
import { requestInUsersScope } from '../api/session-scope';

const USERS_QUERY = `
query Users($pagination: PaginationInput, $filter: UsersFilter, $search: String) {
  users(pagination: $pagination, filter: $filter, search: $search) {
    edges { node { id email name role status createdAt tenantName } }
    pageInfo { totalCount }
  }
}`;

import { useTranslations } from '@rustok/next-fluent/client';

export default function UsersView() {
  const t = useTranslations('users');
  const { scope } = useDashboardSessionScope();
  const access = useUsersAccess();
  if (access.status === 'pending')
    return <p role='status'>{t('detail.loading')}</p>;
  if (access.status === 'unavailable') {
    return (
      <div className='flex items-center gap-2'>
        <p role='alert'>{t('access.unavailable')}</p>
        <Button
          type='button'
          variant='outline'
          size='sm'
          onClick={access.retry}
        >
          {t('refresh')}
        </Button>
      </div>
    );
  }
  if (access.status !== 'allowed' || !scope)
    return <p role='alert'>{t('access.denied')}</p>;

  return (
    <UsersDirectory
      key={scope.key}
      scope={scope}
      canList={access.canList}
      canCreate={access.canCreate}
      canManage={access.canManage}
    />
  );
}

function UsersDirectory({
  scope,
  canList,
  canCreate,
  canManage
}: {
  scope: DashboardSessionScope;
  canList: boolean;
  canCreate: boolean;
  canManage: boolean;
}) {
  const t = useTranslations('users');
  const searchParams = useSearchParams();

  const requestedPage =
    parseAsPositiveSafeInteger.parse(searchParams.get('page') ?? '') ?? 1;
  const perPage = Math.min(
    100,
    parseAsPositiveSafeInteger.parse(searchParams.get('perPage') ?? '') ??
      USERS_DEFAULT_PAGE_SIZE
  );
  const page = Number.isSafeInteger(requestedPage * perPage)
    ? requestedPage
    : 1;
  const search = searchParams.get('email') || searchParams.get('search') || '';
  const roleFilter = searchParams.get('role')?.trim() || '';
  const statusFilter = parseUserDirectoryStatus(searchParams.get('status'));

  const fetchUsers = useCallback(async () => {
    if (!canList) return null;
    return requestInUsersScope<object, UsersResponse>(scope, USERS_QUERY, {
      pagination: { first: perPage, offset: (page - 1) * perPage },
      filter: {
        roleSlug: roleFilter || undefined,
        status: statusFilter
      },
      search: search || undefined
    });
  }, [scope, canList, page, perPage, search, roleFilter, statusFilter]);
  const { result, reload } = useAdminQuery(fetchUsers);
  const users = result.status === 'ready' ? result.data?.users : null;

  return (
    <div className='flex flex-1 flex-col space-y-4'>
      {canCreate && (
        <UserCreationAction
          scope={scope}
          canManage={canManage}
          canList={canList}
          onRefresh={reload}
        />
      )}
      {!canList && <p role='status'>{t('access.listDenied')}</p>}
      {canList && result.status === 'loading' && (
        <p role='status'>{t('detail.loading')}</p>
      )}
      {canList && result.status === 'error' && (
        <div role='alert'>
          <p>{t('toast.load.error')}</p>
          <Button onClick={reload}>{t('detail.reload')}</Button>
        </div>
      )}
      {canList && users && (
        <UsersTable
          data={users.edges.map((edge) => edge.node)}
          totalItems={users.pageInfo.totalCount}
          pagination={{ pageIndex: page - 1, pageSize: perPage }}
          onRoleAssigned={reload}
        />
      )}
      <UserInvitations
        key={JSON.stringify([scope.key, canList, canCreate, canManage])}
        scope={scope}
        canList={canList}
        canCreate={canCreate}
        canManage={canManage}
      />
    </div>
  );
}
