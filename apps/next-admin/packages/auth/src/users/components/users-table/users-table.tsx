'use client';

import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import type { User } from '@/entities/user';
import { useMemo } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { createColumns } from './columns';

interface UsersTableProps {
  data: User[];
  totalItems: number;
  onRoleAssigned: () => void;
}

export function UsersTable({ data, totalItems, onRoleAssigned }: UsersTableProps) {
  const t = useTranslations('users');
  const roleFilterLabel = t('filters.role.slug');
  const columns = useMemo(
    () => createColumns(onRoleAssigned, roleFilterLabel),
    [onRoleAssigned, roleFilterLabel]
  );
  return (
    <DataTableShell
      data={data}
      getRowId={(user) => user.id}
      enableSorting={false}
      columns={columns}
      totalItems={totalItems}
      defaultPageSize={12}
    />
  );
}
