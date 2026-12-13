'use client';

import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import type { User } from '@/entities/user';
import { useMemo } from 'react';
import type { PaginationState } from '@tanstack/react-table';
import { useTranslations } from '@rustok/next-fluent/client';
import { createColumns } from './columns';
import { USER_DIRECTORY_STATUSES } from '../../model/user-status';

export const USERS_DEFAULT_PAGE_SIZE = 12;

interface UsersTableProps {
  data: User[];
  totalItems: number;
  pagination: PaginationState;
  onRoleAssigned: () => void;
}

export function UsersTable({
  data,
  totalItems,
  pagination,
  onRoleAssigned
}: UsersTableProps) {
  const t = useTranslations('users');
  const roleFilterLabel = t('filters.role.slug');
  const statusFilterLabel = t('table.status.header');
  const active = t('table.status.active');
  const inactive = t('table.status.inactive');
  const banned = t('table.status.banned');
  const columns = useMemo(() => {
    const labels = { ACTIVE: active, INACTIVE: inactive, BANNED: banned };
    return createColumns(
      onRoleAssigned,
      roleFilterLabel,
      statusFilterLabel,
      USER_DIRECTORY_STATUSES.map((value) => ({ value, label: labels[value] }))
    );
  }, [
    onRoleAssigned,
    roleFilterLabel,
    statusFilterLabel,
    active,
    inactive,
    banned
  ]);
  return (
    <DataTableShell
      data={data}
      getRowId={(user) => user.id}
      enableSorting={false}
      columns={columns}
      totalItems={totalItems}
      defaultPageSize={USERS_DEFAULT_PAGE_SIZE}
      serverPagination={pagination}
    />
  );
}
