'use client';

import { graphqlRequest } from '@/shared/api/graphql';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useCallback } from 'react';
import { useSearchParams } from 'next/navigation';
import type { UsersResponse } from '@/entities/user';
import { UsersTable } from './users-table';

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

  const page = Math.max(1, Number(searchParams.get('page')) || 1);
  const perPage = Math.max(1, Number(searchParams.get('perPage')) || 12);
  const search = searchParams.get('email') || searchParams.get('search') || '';
  const roleFilter = searchParams.get('role') || '';
  const statusFilter = searchParams.get('status') || '';

  const fetchUsers = useCallback(async () => {
    if (!scope) throw new Error(t('toast.load.error'));
    const after =
      page > 1 ? btoa(String((page - 1) * perPage - 1)) : undefined;
    return graphqlRequest<object, UsersResponse>(
      USERS_QUERY,
      {
        pagination: { first: perPage, after },
        filter: {
          role: roleFilter ? roleFilter.toUpperCase() : undefined,
          status: statusFilter ? statusFilter.toUpperCase() : undefined
        },
        search: search || undefined
      },
      undefined,
      scope.tenantSlug,
      { tenantId: scope.tenantId, expectedSessionId: scope.sessionId }
    );
  }, [scope, page, perPage, search, roleFilter, statusFilter, t]);
  const { result, reload } = useAdminQuery(fetchUsers);
  if (result.status === 'loading') return <p role='status'>{t('detail.loading')}</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  const { edges, pageInfo } = result.data.users;

  return (
    <div className='flex flex-1 flex-col space-y-4'>
      <UsersTable data={edges.map((edge) => edge.node)} totalItems={pageInfo.totalCount} onRoleAssigned={reload} />
    </div>
  );
}
