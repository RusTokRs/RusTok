'use client';

import { graphqlRequest } from '@/shared/api/graphql';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useCallback } from 'react';
import { useSearchParams } from 'next/navigation';
import type { UsersResponse } from '@/entities/user';
import { parseAsPositiveSafeInteger } from '@/shared/lib/parsers';
import { USERS_DEFAULT_PAGE_SIZE, UsersTable } from './users-table';
import { parseUserDirectoryStatus } from '../model/user-status';
import { UserCreationAction } from './user-creation-action';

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
  const searchParams = useSearchParams();

  const requestedPage = parseAsPositiveSafeInteger.parse(searchParams.get('page') ?? '') ?? 1;
  const perPage = Math.min(
    100,
    parseAsPositiveSafeInteger.parse(searchParams.get('perPage') ?? '') ?? USERS_DEFAULT_PAGE_SIZE
  );
  const page = Number.isSafeInteger(requestedPage * perPage) ? requestedPage : 1;
  const search = searchParams.get('email') || searchParams.get('search') || '';
  const roleFilter = searchParams.get('role')?.trim() || '';
  const statusFilter = parseUserDirectoryStatus(searchParams.get('status'));

  const fetchUsers = useCallback(async () => {
    if (!scope) throw new Error(t('toast.load.error'));
    return graphqlRequest<object, UsersResponse>(
      USERS_QUERY,
      {
        pagination: { first: perPage, offset: (page - 1) * perPage },
        filter: {
          roleSlug: roleFilter || undefined,
          status: statusFilter
        },
        search: search || undefined
      },
      undefined,
      scope.tenantSlug,
      { tenantId: scope.tenantId, expectedSessionId: scope.sessionId }
    );
  }, [scope, page, perPage, search, roleFilter, statusFilter, t]);
  const { result, reload } = useAdminQuery(fetchUsers);
  const users = result.status === 'ready' ? result.data.users : null;

  return (
    <div className='flex flex-1 flex-col space-y-4'>
      {scope && <UserCreationAction key={scope.key} scope={scope} onRefresh={reload} />}
      {result.status === 'loading' && <p role='status'>{t('detail.loading')}</p>}
      {result.status === 'error' && <p role='alert'>{result.message}</p>}
      {users && (
        <UsersTable
          data={users.edges.map((edge) => edge.node)}
          totalItems={users.pageInfo.totalCount}
          pagination={{ pageIndex: page - 1, pageSize: perPage }}
          onRoleAssigned={reload}
        />
      )}
    </div>
  );
}
